use super::super::stamp::compute_provision_stamp;
use super::super::REMOTE_DIR;
use super::*;
use bm_proto::Machine;

/// Push only the small derived voice store when the weights are already in
/// sync on the box or come from Hugging Face; otherwise push the full model
/// tree (or fetch its release).
fn install_models_or_store(
    ssh: &Ssh,
    layout: &crate::Layout,
    release: Option<&crate::artifact::ModelsRelease>,
    live: Option<&tokio::sync::mpsc::UnboundedSender<String>>,
    store_only: bool,
    hf_weights: bool,
) -> anyhow::Result<String> {
    if store_only {
        ssh.install_voice_store(layout, live, hf_weights)
    } else {
        ssh.install_models(layout, release, live)
    }
}

/// What one provision run produced.
pub struct Provisioned {
    pub probe: Probe,
    pub lines: Vec<String>,
    pub worker_restart_failed: Option<String>,
}

impl Provisioned {
    fn stopped(probe: Probe, log: LiveLog) -> Self {
        Self {
            probe,
            lines: log.lines,
            worker_restart_failed: None,
        }
    }
}

/// Full onboarding for one machine: probe, then push only what is missing.
#[allow(clippy::too_many_arguments)]
pub fn provision(
    m: &Machine,
    ssh: Ssh,
    layout: &crate::Layout,
    agent_binary: &Path,
    tts_binary: &Path,
    tts_runtime: Option<&Path>,
    agent_version: &str,
    force: bool,
    initial_probe: Option<Probe>,
    live: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    // `owner/name` of the releases that host the model artifact. `None` reads
    release_repo: Option<&str>,
) -> Provisioned {
    // Cloned, not moved: the install steps below borrow the original for
    let tag = m.handle();
    let mut log = LiveLog::new(live.clone());

    let mut probe = match initial_probe {
        Some(p) => {
            log.push(format!("[{}] {}", tag, p.summary()));
            p
        }
        None => {
            log.push(format!("[{}] probing {}", tag, ssh.target));
            let p = ssh.probe(&layout.engine);
            log.push(format!("[{}] {}", tag, p.summary()));
            p
        }
    };
    if !probe.reachable {
        log.push(format!("[{}] unreachable, aborting provision", tag));
        return Provisioned::stopped(probe, log);
    }

    // Where the weights come from, resolved once: the release named by the
    let settings = crate::config::Settings::load(&layout.settings());
    let hf_engine = crate::voices::prefers_hf_source(&layout.engine);
    let repo = release_repo
        .map(str::to_string)
        .unwrap_or_else(|| settings.models_release.clone());
    // A URL resolves against the R2 preset bucket; `owner/name` keeps the
    // GitHub path. R2/GitHub stays one path; an engine that prefers Hugging
    // Face falls back to its pinned files on the box when no bundle matches.
    let release = if crate::artifact::is_preset_url(repo.trim()) {
        match crate::artifact::ModelsRelease::for_r2(repo.trim(), &layout.engine) {
            // Only this host's own bake: every box is verified against the
            // checksum list this host writes, so a bucket that has moved on
            // without the host is a fetch that would land and then fail.
            Ok(r) if r.is_bake(&layout.models_dir()) => Some(r),
            Ok(_) if hf_engine => None,
            Ok(r) => {
                log.push(format!(
                    "[{}] the preset bucket publishes {} ({}), not this host's bake — the weights travel over the push",
                    tag,
                    r.tag,
                    crate::artifact::tag_for(&r.hash)
                ));
                None
            }
            Err(_) if hf_engine => None,
            Err(e) => {
                log.push(format!(
                    "[{}] preset bucket unreachable ({e:#}), the weights travel over the push",
                    tag
                ));
                None
            }
        }
    } else {
        crate::artifact::ModelsRelease::resolve(&layout.models_dir(), &repo)
    };
    let hf_weights = weights_from_hf(&layout.engine, release.is_some());
    if hf_weights {
        let source = crate::voices::hf_source(&layout.engine)
            .map(|s| format!(" ({})", s.repo))
            .unwrap_or_default();
        log.push(format!(
            "[{}] models come from Hugging Face{source} — no release bundle used",
            tag
        ));
    } else if !hf_engine && repo.trim().is_empty() {
        log.push(format!(
            "[{}] no models release configured, the weights travel over the push",
            tag
        ));
    }

    // And the profile pack, from the same shape of setting and for the same
    // A released pack is the **checkout's** profile: its tag, its manifest and
    let pack = if layout.owns_assets() {
        None
    } else if crate::artifact::is_preset_url(settings.packs_release.trim()) {
        // A URL floats on the pack's latest.json rather than the checkout
        // pointer the GitHub path pins to; the pointer still names the pack.
        let name = crate::profile::in_force(layout)
            .ok()
            .map(|b| b.pack.name)
            .unwrap_or_default();
        match crate::artifact::PackRelease::for_r2(settings.packs_release.trim(), &name) {
            Ok(r) => Some(r),
            Err(e) => {
                log.push(format!(
                    "[{}] preset bucket unreachable ({e:#}), so assets/ travels over the push",
                    tag
                ));
                None
            }
        }
    } else {
        crate::artifact::PackRelease::resolve(&layout.root, &settings.packs_release)
    };
    if !settings.packs_release.trim().is_empty() {
        if layout.owns_assets() {
            log.push(format!(
                "[{}] packs_release is set but this workspace composes its own assets/ — the book's tree travels in the bundle, not as a pack release",
                tag
            ));
        } else if pack.is_none() {
            let binding = crate::profile::in_force(layout).ok();
            let pointer = binding
                .as_ref()
                .map(|b| format!("{} (version {:?})", b.pack.name, b.pack.version))
                .unwrap_or_else(|| "no profile binding".to_string());
            log.push(format!(
                "[{}] packs_release is set but {} names no versioned pack, so assets/ travels over the push \
                 (re-publish it: tools/profile.sh pack <name> --version <v> && gh release create {}-pack-v<v> …)",
                tag,
                pointer,
                binding.map(|b| b.pack.name).unwrap_or_default(),
            ));
        }
    }

    // Before anything is pushed: the sources bundle is `tar` + `zstd`, so the
    match ssh.ensure_zstd() {
        Ok(v) => log.push(format!("[{}] {v}", tag)),
        Err(e) => log.push(format!("[{}] zstd check failed: {e}", tag)),
    }

    // Self-healing enrollment: the manifest may name clones the pushed store
    let baked = crate::pool::bake_missing_voices(layout);
    if !baked.is_empty() {
        log.push(format!(
            "[{}] baked {} voice(s) into models/voices.json: {}",
            tag,
            baked.len(),
            baked.join(", ")
        ));
    }

    // What this box's own policy says it may run decides what it must hold. A
    let stages = super::super::sources::stages_of(&m.effective_task_policy());
    let local_stamp = match compute_provision_stamp(
        layout,
        &stages,
        agent_version,
        agent_binary,
        pack.as_ref(),
    ) {
        Ok(s) => s,
        Err(e) => {
            probe.note = format!("cannot read the sources it would push: {e:#}");
            log.push(format!("[{}] {}", tag, probe.note));
            return Provisioned::stopped(probe, log);
        }
    };
    let remote_stamp = probe.stamp.as_ref();

    // **And** the pack. With a release configured the bundle carries no
    let sources_match = !force
        && remote_stamp
            .map(|s| s.sources_in_sync(&local_stamp))
            .unwrap_or(false);
    let pack_match = !force
        && remote_stamp
            .map(|s| s.pack_in_sync(&local_stamp))
            .unwrap_or(false);
    // The voice store now travels inside `models/`, so `tts_hash` covers it and
    let manifest = crate::pool::load_manifest(&layout.voices_manifest());
    // An *unknown* roster is not a missing one. The probe cannot read the
    // roster when the sidecar is not answering, and reading that as "this box
    // knows none of the declared voices" would answer a down sidecar with a
    let models_match = if hf_weights {
        voice_store_synced(&probe, &local_stamp, &manifest, force)
    } else {
        models_synced(&probe, &local_stamp, &manifest, force)
    };
    let store_only = hf_weights
        || can_push_store_only(
            &layout.engine,
            release.is_some(),
            probe.models_present,
            remote_stamp,
            &local_stamp,
            force,
        );

    // What the box already is, asked once. This gates the install steps at the
    let configured = probe.provision_configured(&layout.engine, agent_version);
    let already = configured && !force;
    // A voice change is a model-store change. Remember that we pushed the
    let mut models_pushed = false;
    // And the same flag for the binary itself, which is the one that matters
    let mut tts_pushed = false;
    let mut agent_redeployed = false;
    let mut worker_restart_failed: Option<String> = None;
    // Read here, beside `already`, so the two cannot disagree about what this
    let installs = may_install(configured, force);

    if already {
        log.push(format!(
            "[{}] already configured (agent {} + tts sidecar)",
            tag, agent_version
        ));
        // The version string cannot see a rebuild: every dev build between
        if !remote_stamp
            .map(|s| s.agent_in_sync(&local_stamp))
            .unwrap_or(false)
        {
            match ssh.install_agent(agent_binary, live.as_ref()) {
                Ok(v) => {
                    agent_redeployed = true;
                    log.push(format!(
                        "[{}] agent binary drifted, redeployed (reports version {v})",
                        tag
                    ));
                }
                Err(e) => log.push(format!("[{}] agent redeploy failed: {e}", tag)),
            }
        }
        // The sidecar binary, on the same reasoning as the agent above.
        if !remote_stamp
            .map(|s| s.tts_bin_in_sync(&local_stamp))
            .unwrap_or(false)
        {
            match ssh.install_tts_runtime(&layout.engine, tts_binary, tts_runtime, live.as_ref()) {
                Ok(v) => {
                    tts_pushed = true;
                    log.push(format!("[{}] sidecar drifted, redeployed, {v}", tag));
                }
                Err(e) => log.push(format!("[{}] sidecar redeploy failed: {e}", tag)),
            }
        }
        if sources_match {
            log.push(format!("[{}] sources in sync (cache match)", tag));
        } else {
            // One artifact, pushed whole. The hash in the bundle's name is the
            match ssh.install_sources(
                layout,
                &stages,
                pack.as_ref(),
                if force { None } else { remote_stamp },
                live.as_ref(),
            ) {
                Ok(lines) => {
                    for l in lines {
                        log.push(format!("[{}] {l}", tag));
                    }
                }
                Err(e) => log.push(format!("[{}] sources push failed: {e}", tag)),
            }
        }

        // The voice store lives in `models/voices.json`, not in `voices.json`.
        if models_match {
            if hf_weights {
                log.push(format!("[{}] voice store in sync (cache match)", tag));
            } else {
                log.push(format!("[{}] models in sync (cache match)", tag));
            }
        } else {
            if hf_weights {
                log.push(format!(
                    "[{}] pushing voice store (weights fetched from Hugging Face by the worker)",
                    tag
                ));
            } else {
                log.push(format!("[{}] pushing models/voice store", tag));
            }
            match install_models_or_store(
                &ssh,
                layout,
                release.as_ref(),
                live.as_ref(),
                store_only,
                hf_weights,
            ) {
                Ok(v) => {
                    models_pushed = true;
                    log.push(format!("[{}] {v}", tag));
                }
                Err(e) => {
                    log.push(format!("[{}] model sync failed: {e}", tag));
                    return Provisioned::stopped(probe, log);
                }
            }
        }
    } else {
        if let Err(e) = ssh.ensure_root(&layout.engine) {
            log.push(format!("[{}] ensure_root failed: {e}", tag));
            return Provisioned::stopped(probe, log);
        }
        log.push(format!("[{}] worker root ready (~/{REMOTE_DIR})", tag));

        match ssh.install_agent(agent_binary, live.as_ref()) {
            Ok(v) => {
                agent_redeployed = true;
                log.push(format!("[{}] agent installed, reports version {v}", tag));
            }
            Err(e) => {
                log.push(format!("[{}] agent install failed: {e}", tag));
                return Provisioned::stopped(probe, log);
            }
        }

        if sources_match {
            log.push(format!("[{}] sources in sync (cache match)", tag));
        } else {
            match ssh.install_sources(
                layout,
                &stages,
                pack.as_ref(),
                if force { None } else { remote_stamp },
                live.as_ref(),
            ) {
                Ok(lines) => {
                    for l in lines {
                        log.push(format!("[{}] {l}", tag));
                    }
                }
                Err(e) => log.push(format!("[{}] sources push failed: {e}", tag)),
            }
        }

        let tts_in_sync = remote_stamp.is_some_and(|s| s.tts_bin_in_sync(&local_stamp));
        if !probe.tts_bin_present || !probe.tts_runtime_ok() || force || !tts_in_sync {
            log.push(format!(
                "[{}] installing the TTS sidecar binary + runtime",
                tag
            ));
            match ssh.install_tts_runtime(&layout.engine, tts_binary, tts_runtime, live.as_ref()) {
                Ok(v) => log.push(format!("[{}] {v}", tag)),
                Err(e) => {
                    log.push(format!("[{}] {e}", tag));
                    return Provisioned::stopped(probe, log);
                }
            }
        } else {
            log.push(format!(
                "[{}] TTS sidecar binary already present, skipped",
                tag
            ));
        }

        // 668 MB, and the reason `tts_hash` exists: a re-provision with nothing
        if models_match {
            if hf_weights {
                log.push(format!("[{}] voice store in sync (cache match)", tag));
            } else {
                log.push(format!("[{}] models in sync (cache match)", tag));
            }
        } else {
            if hf_weights {
                log.push(format!(
                    "[{}] pushing voice store (weights fetched from Hugging Face by the worker)",
                    tag
                ));
            } else {
                log.push(format!("[{}] pushing models/voice store", tag));
            }
            match install_models_or_store(
                &ssh,
                layout,
                release.as_ref(),
                live.as_ref(),
                store_only,
                hf_weights,
            ) {
                Ok(v) => {
                    models_pushed = true;
                    log.push(format!("[{}] {v}", tag));
                }
                Err(e) => {
                    log.push(format!("[{}] {e}", tag));
                    return Provisioned::stopped(probe, log);
                }
            }
        }
    }

    if !pack_match {
        if let Some(r) = pack.as_ref() {
            match ssh.install_pack(layout, r, live.as_ref()) {
                Ok(line) => log.push(format!("[{}] {line}", tag)),
                Err(e) => log.push(format!("[{}] pack push failed: {e}", tag)),
            }
        }
    }

    // The cluster token: what lets this worker tell its own inductor from
    match crate::token::read(&layout.root) {
        Some(token) => match ssh.write_cluster_token(&token) {
            Ok(()) => log.push(format!(
                "[{}] cluster token {} (owner-only on the box)",
                tag,
                &token[..8.min(token.len())]
            )),
            Err(e) => log.push(format!("[{}] cluster token failed: {e}", tag)),
        },
        None => log.push(format!(
            "[{}] no cluster token on this inductor, `serve` generates one; a worker started with --serve-tasks will refuse to run until it does",
            tag
        )),
    }

    // The worker's agent gate checks this pointer at startup: sources above
    match crate::profile::in_force(layout) {
        Ok(binding) => match ssh.write_profile_pointer(&binding) {
            Ok(()) => log.push(format!(
                "[{}] profile pointer: {} ({})",
                tag,
                crate::profile::label(&binding),
                &binding.pack.hash[..12.min(binding.pack.hash.len())]
            )),
            Err(e) => log.push(format!("[{}] profile pointer failed: {e}", tag)),
        },
        Err(_) => log.push(format!(
            "[{}] no local profile pointer, load one first (`:profile` in the dashboard, or `tools/profile.sh unpack <name>`), or this worker will refuse to start",
            tag
        )),
    }

    // Enrollment moved off the worker, it needs the encoder, which is not on a
    {
        let manifest: std::collections::HashMap<String, String> = serde_json::from_str(
            &std::fs::read_to_string(layout.voices_manifest()).unwrap_or_default(),
        )
        .unwrap_or_default();
        if !manifest.is_empty() {
            let store: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(layout.tts_voices()).unwrap_or_default(),
            )
            .unwrap_or(serde_json::Value::Null);
            let presets = store.get("presets").and_then(|v| v.as_object());
            let missing: Vec<&str> = manifest
                .keys()
                .filter(|n| !n.starts_with('_'))
                .filter(|n| presets.is_none_or(|p| !p.contains_key(*n)))
                .map(|s| s.as_str())
                .collect();
            if !missing.is_empty() {
                log.push(format!(
                    "[{}] declared in voices.json but missing from models/voices.json: {}, enroll on this machine and re-bake, or a render naming one will fail here",
                    tag,
                    missing.join(", ")
                ));
            }
        }
    }

    match ssh.ensure_opencode(installs) {
        Ok(v) => log.push(format!("[{}] {v}", tag)),
        Err(e) => log.push(format!("[{}] opencode check failed: {e}", tag)),
    }

    // The merge stage's encoder: an ensure on every provision, so a box that
    match ssh.ensure_ffmpeg() {
        Ok(v) if v.starts_with("FFMPEG-OK") => log.push(format!("[{}] {v}", tag)),
        Ok(v) => log.push(format!(
            "[{}] {v}, merge stays disabled on this box until ffmpeg is present (apt/dnf install ffmpeg)",
            tag
        )),        Err(e) => log.push(format!("[{}] ffmpeg install check failed: {e}", tag)),
    }

    // The merge stage's second engine. The voice treatment (room, character,
    match ssh.ensure_sox() {
        Ok(v) if v.starts_with("SOX-OK") => log.push(format!("[{}] {v}", tag)),
        Ok(v) => log.push(format!(
            "[{}] {v}, merge stays disabled on this box until sox is present (apt/dnf install sox)",
            tag
        )),
        Err(e) => log.push(format!("[{}] sox install check failed: {e}", tag)),
    }
    // The sidecar loads its voice roster at startup. A models push therefore

    if models_pushed || tts_pushed {
        match ssh.stop_tts() {
            Ok(()) if models_pushed && probe.tts_up => {
                log.push(format!("[{}] stopped TTS to reload the voice store", tag))
            }
            Ok(()) if tts_pushed => log.push(format!(
                "[{}] stopped TTS so the new sidecar binary is the one that runs",
                tag
            )),
            Ok(()) => log.push(format!("[{}] cleared stale TTS process", tag)),
            Err(e) => log.push(format!(
                "[{}] could not stop TTS for voice reload: {e}",
                tag
            )),
        }
    }

    // Waits for ready, so this line is a fact and not a hope, see `start_tts`.
    // An HF engine on a fresh box has no weights yet: the worker fetches them
    // first, so starting the sidecar here would only wait out its timeout.
    if hf_weights && !probe.models_present {
        log.push(format!(
            "[{}] TTS sidecar deferred: the worker fetches the {} model from Hugging Face first",
            tag, layout.engine
        ));
    } else {
        match ssh.start_tts(&layout.engine) {
            Ok(v) if v.starts_with("TTS-STARTING") => log.push(format!(
                "[{}] {v}, the worker will wait for it rather than start a second one; re-run the probe if renders are slow to begin",
                tag
            )),
            Ok(v) => log.push(format!("[{}] tts: {v}", tag)),
            Err(e) => log.push(format!("[{}] could not start tts: {e}", tag)),
        }
    }

    // A replaced file does not affect the running process; restart once all
    // pointers and files are final.
    if agent_redeployed {
        if m.expires_at
            .is_some_and(|until| until <= bm_proto::now_secs())
        {
            log.push(format!(
                "[{}] new agent installed, but this box is past its deadline — worker not restarted",
                tag
            ));
        } else {
            match ssh.restart_worker_if_running(&m.addr, m.expires_at) {
                Ok(Some(pid)) => log.push(format!(
                    "[{}] worker restarted on the new agent (pid {pid})",
                    tag
                )),
                Ok(None) => log.push(format!(
                    "[{}] new agent installed — no running worker to restart",
                    tag
                )),
                Err(e) => {
                    let why = format!("worker restart failed: {e}");
                    worker_restart_failed = Some(why.clone());
                    log.push(format!(
                        "[{}] new agent installed, but {why} — run provision again to retry",
                        tag
                    ));
                }
            }
        }
    }

    // Re-probe so the caller records the post-provision truth.
    let after = ssh.probe(&layout.engine);
    // Only a configured box may record its stamp: writing it after a failed
    // run tells the next provision that these artifacts are already in sync
    // when they are not.
    if after.provision_configured(&layout.engine, agent_version) && worker_restart_failed.is_none() {
        let _ = ssh.write_provision_stamp(&local_stamp);
    }
    log.push(format!("[{}] after provision: {}", tag, after.summary()));
    // Named on its own line, not just inside the summary: a merge offered to
    // a box that cannot mix is a task that fails after the work is done, so
    // the capability gate withholds it — this line says which tool is why.
    if !after.ffmpeg_present {
        log.push(format!(
            "[{}] ffmpeg is not on PATH, this box can crawl/digest/render but advertises no merge capability; install it (apt install ffmpeg / dnf install ffmpeg), the next probe picks it up",
            tag
        ));
    }
    // Same warning for the second engine, and here the capability gate means
    if !after.sox_present {
        log.push(format!(
            "[{}] sox is not on PATH, this box can crawl/digest/render but advertises no merge capability; install it (apt install sox / dnf install sox), the next probe picks it up",
            tag
        ));
    }
    // Single-source-of-truth check, against the fresh probe: a store holding
    {
        let engine = crate::config::Settings::load(&layout.settings()).engine;
        let manifest: std::collections::HashMap<String, String> = serde_json::from_str(
            &std::fs::read_to_string(layout.voices_manifest()).unwrap_or_default(),
        )
        .unwrap_or_default();
        let pool = crate::pool::load_pool(&layout.voice_pool());
        let catalogue: Vec<String> = crate::voices::offline_voices(&engine)
            .iter()
            .map(|v| v.name.clone())
            .collect();
        let strays = undeclared_voices(&after.voices, &manifest, &pool, &catalogue);
        if !strays.is_empty() {
            log.push(format!(
                "[{}] voices in store but declared nowhere (not a preset, not in voices.json, not pooled): {}, add each with its refs/ clip to voices.json and provision again, or drop it from the store; remote renders 500 until then",
                tag,
                strays.join(", ")
            ));
        }
    }
    Provisioned {
        probe: after,
        lines: log.lines,
        worker_restart_failed,
    }
}
