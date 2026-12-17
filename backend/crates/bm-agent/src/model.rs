//! Worker model keeper: fetch the engine model when it is missing.
//!
//! Public Hugging Face repositories download directly. Gated ones wait for a
//! host grant and fetch through the inductor, which holds the HF token.

use super::*;
use bm_core::model as core_model;
use bm_core::{voices, Layout};
use bm_proto::{ModelGrant, ModelState, ModelStatus};

const IDLE_SLEEP: Duration = Duration::from_secs(2);
const RETRY_BACKOFF: Duration = Duration::from_secs(30);
const UNREACHABLE_BACKOFF: Duration = Duration::from_secs(60);

/// Start the keeper on its own task. It owns `Progress.model`.
pub(crate) async fn model_keeper(layout: Layout, shared: Shared, proxy_base: String) {
    let engine = layout.engine.clone();
    let mut grant: Option<ModelGrant> = None;
    let mut retry_at: Option<Instant> = None;
    let mut last_failed: Option<ModelStatus> = None;
    loop {
        if let Ok(mut p) = shared.lock() {
            if let Some(g) = p.model_grant.take() {
                if g.engine == engine {
                    grant = Some(g);
                }
            }
        }
        let disk = core_model::status_at(&layout.models_dir(), &engine);
        if disk.state == ModelState::Ready {
            grant = None;
            retry_at = None;
            last_failed = None;
            publish(&shared, disk);
            tokio::time::sleep(IDLE_SLEEP).await;
            continue;
        }
        let Some(source) = voices::hf_source(&engine) else {
            // Non-HF engines get their weights from host provisioning.
            publish(&shared, disk);
            tokio::time::sleep(IDLE_SLEEP).await;
            continue;
        };
        let view = core_model::worker_view(disk.clone());
        let needs_fetch = matches!(
            disk.state,
            ModelState::Missing | ModelState::Broken | ModelState::Outdated
        );
        let wants_download = needs_fetch && (!source.gated || grant.is_some());
        if !wants_download {
            if source.gated && needs_fetch {
                publish(&shared, view);
            } else if let Some(failed) = &last_failed {
                publish(&shared, failed.clone());
            } else {
                publish(&shared, disk);
            }
            tokio::time::sleep(IDLE_SLEEP).await;
            continue;
        }
        if let Some(at) = retry_at {
            if Instant::now() < at {
                if let Some(failed) = &last_failed {
                    publish(&shared, failed.clone());
                }
                tokio::time::sleep(IDLE_SLEEP).await;
                continue;
            }
        }
        let grant_now = grant.clone();
        let had_grant = grant_now.is_some();
        let model_base = grant_now.as_ref().map(|g| {
            format!(
                "{}/api/model/file/{}",
                proxy_base.trim_end_matches('/'),
                g.id
            )
        });
        let layout_for_job = layout.clone();
        let shared_for_job = shared.clone();
        let engine_for_job = engine.clone();
        let result = tokio::task::spawn_blocking(move || {
            run_download(
                &layout_for_job,
                source,
                model_base.as_deref(),
                &engine_for_job,
                &shared_for_job,
            )
        })
        .await
        .unwrap_or_else(|e| {
            Err(core_model::ModelError::Unreachable(format!(
                "download task failed: {e}"
            )))
        });
        match result {
            Ok(status) => {
                grant = None;
                retry_at = None;
                last_failed = None;
                publish(&shared, status);
                println!("model {engine} ready");
            }
            Err(err) => {
                let failed = failure_status(&engine, &err);
                if had_grant || matches!(err, core_model::ModelError::Unauthorized(_)) {
                    grant = None;
                }
                if matches!(err, core_model::ModelError::Unreachable(_)) {
                    retry_at = Some(Instant::now() + UNREACHABLE_BACKOFF);
                } else {
                    retry_at = Some(Instant::now() + RETRY_BACKOFF);
                }
                println!("model {engine}: {err}");
                last_failed = Some(failed);
                publish(&shared, last_failed.clone().unwrap());
            }
        }
    }
}

fn publish(shared: &Shared, status: ModelStatus) {
    if let Ok(mut p) = shared.lock() {
        p.model = Some(status);
    }
}

fn set_state(shared: &Shared, engine: &str, state: ModelState, detail: Option<String>) {
    if let Ok(mut p) = shared.lock() {
        let mut s = ModelStatus::new(engine, state);
        s.detail = detail;
        p.model = Some(s);
    }
}

fn failure_status(engine: &str, err: &core_model::ModelError) -> ModelStatus {
    match err {
        core_model::ModelError::Unauthorized(m) => {
            ModelStatus::new(engine, ModelState::NeedsGrant).with_detail(m.clone())
        }
        core_model::ModelError::Unreachable(m) => {
            ModelStatus::new(engine, ModelState::Unreachable).with_detail(m.clone())
        }
        core_model::ModelError::Corrupt(m) => {
            ModelStatus::new(engine, ModelState::Broken).with_detail(m.clone())
        }
    }
}

fn run_download(
    layout: &Layout,
    source: &voices::HfSource,
    proxy_base: Option<&str>,
    engine: &str,
    shared: &Shared,
) -> Result<ModelStatus, core_model::ModelError> {
    let dir = layout.models_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| core_model::ModelError::Unreachable(format!("{}: {e}", dir.display())))?;
    // The worker never reads a Hugging Face token: public repos need none,
    // gated ones travel through the host's grant proxy.
    let token: Option<&str> = None;
    for file in source.files {
        set_state(
            shared,
            engine,
            ModelState::Fetching,
            Some(format!("{} — 0 MB", file.name)),
        );
        let url = match proxy_base {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), file.name),
            None => core_model::hf_url(source, file),
        };
        let dest = dir.join(file.name);
        let mut last_pct = u64::MAX;
        core_model::fetch_file(
            &url,
            token,
            &dest,
            file.sha256,
            file.bytes,
            &mut |done, total| {
                let pct = total
                    .map(|t| done.saturating_mul(100).checked_div(t).unwrap_or(100))
                    .unwrap_or(0);
                if pct != last_pct && pct % 5 == 0 {
                    last_pct = pct;
                    set_state(
                        shared,
                        engine,
                        ModelState::Fetching,
                        Some(format!("{} — {pct}%", file.name)),
                    );
                }
            },
        )?;
    }
    set_state(shared, engine, ModelState::Verifying, None);
    core_model::write_hf_manifest(layout, source)?;
    let _ = bm_core::pool::ensure_voice_store(layout);
    let status = core_model::verify_model(layout);
    if status.state != ModelState::Ready {
        return Err(core_model::ModelError::Corrupt(status.headline()));
    }
    Ok(status)
}
