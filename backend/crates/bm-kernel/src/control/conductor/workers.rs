//! Worker roster, SSH provisioning, local spawn, relay controls, and policy patching.

use super::*;
use crate::grant;
use bm_protocol::{
    ConfiguredWorker, GrantScope, HostProbe, ProbeRequest, WorkerGrantClaims,
    WorkerGrantResponse, WorkerKind, WorkerPolicyPatch,
};
use serde::Deserialize;

const DEFAULT_GRANT_TTL_SECS: u64 = 15 * 60;

/// Single-quotes a remote path for `sh`, keeping a leading `~/` expandable.
fn shell_path(value: &str) -> String {
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    if let Some(rest) = value.strip_prefix("~/") {
        format!("~/{}", quote(rest))
    } else if value == "~" {
        "~".to_owned()
    } else {
        quote(value)
    }
}

fn read_configured_workers(workspace_dir: &std::path::Path) -> Vec<ConfiguredWorker> {
    let Ok(ws) = Workspace::open_dir(workspace_dir) else {
        return Vec::new();
    };
    ws.settings()
        .get("workers")
        .and_then(|v| serde_json::from_value::<Vec<ConfiguredWorker>>(v.clone()).ok())
        .unwrap_or_default()
}

fn upsert_configured_worker(
    workspace_dir: &std::path::Path,
    entry: ConfiguredWorker,
) -> Result<Vec<ConfiguredWorker>> {
    let mut ws = Workspace::open_dir(workspace_dir)?;
    let mut list = read_configured_workers(workspace_dir);
    list.retain(|w| w.alias != entry.alias);
    list.push(entry);
    let mut settings = ws.settings().clone();
    settings.set("workers", serde_json::to_value(&list)?)?;
    ws.set_settings(settings)?;
    Ok(list)
}

fn find_worker_key(map: &BTreeMap<String, WorkerSummary>, id: &str) -> ApiResult<String> {
    map.get(id)
        .map(|w| w.worker_id.clone())
        .or_else(|| map.values().find(|w| w.alias == id).map(|w| w.worker_id.clone()))
        .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))
}

pub(super) async fn get_configured_workers(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> Json<Vec<ConfiguredWorker>> {
    Json(read_configured_workers(&state.workspace_dir))
}

pub(super) async fn save_configured_worker(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(entry): Json<ConfiguredWorker>,
) -> ApiResult<Json<Vec<ConfiguredWorker>>> {
    if entry.alias.trim().is_empty() {
        return Err(ApiError::bad_request("worker alias is required"));
    }
    let _ws_guard = state
        .ws_lock
        .lock()
        .map_err(|_| ApiError::internal("workspace lock poisoned"))?;
    let list = upsert_configured_worker(&state.workspace_dir, entry)?;
    state.invalidate_workspace_cache();
    Ok(Json(list))
}

pub(super) async fn delete_configured_worker(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(alias): AxumPath<String>,
) -> ApiResult<Json<Vec<ConfiguredWorker>>> {
    let _ws_guard = state
        .ws_lock
        .lock()
        .map_err(|_| ApiError::internal("workspace lock poisoned"))?;
    let mut ws = Workspace::open_dir(&state.workspace_dir)?;
    let mut list = read_configured_workers(&state.workspace_dir);
    list.retain(|w| w.alias != alias);
    let mut settings = ws.settings().clone();
    if let Ok(val) = serde_json::to_value(&list) {
        if settings.set("workers", val).is_ok() {
            let _ = ws.set_settings(settings);
        }
    }
    state.invalidate_workspace_cache();
    Ok(Json(list))
}

pub(super) async fn probe_worker_host(
    _auth: Authed,
    Json(req): Json<ProbeRequest>,
) -> ApiResult<Json<HostProbe>> {
    let host = req.host.trim().to_owned();
    if host.is_empty() {
        return Err(ApiError::bad_request("host (user@host) is required"));
    }
    let identity_file = req
        .identity_file
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let probe = tokio::task::spawn_blocking(move || {
        crate::probe::probe_ssh(&host, identity_file.as_deref())
    })
    .await
    .map_err(|e| ApiError::internal(format!("probe task failed: {e}")))??;
    Ok(Json(probe))
}

#[derive(Debug, Deserialize)]
pub(super) struct ProvisionRequest {
    host: String,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    identity_file: Option<String>,
}

pub(super) async fn provision_ssh_worker(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(req): Json<ProvisionRequest>,
) -> ApiResult<Json<Value>> {
    let host = req.host.trim().to_owned();
    if host.is_empty() {
        return Err(ApiError::bad_request("host (user@host) is required"));
    }
    let alias = req
        .alias
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            host.split('@')
                .next_back()
                .unwrap_or(&host)
                .split('.')
                .next()
                .unwrap_or("remote")
                .to_owned()
        });
    let dir = req
        .dir
        .clone()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| "~/bm-worker".to_owned());
    let identity_file = req
        .identity_file
        .clone()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    {
        let mut inflight = state
            .provisioning
            .write()
            .map_err(|_| ApiError::internal("provisioning lock poisoned"))?;
        if !inflight.insert(alias.clone()) {
            return Err(ApiError::conflict(format!(
                "@{alias} is already provisioning"
            )));
        }
    }

    let _ = upsert_configured_worker(
        &state.workspace_dir,
        ConfiguredWorker {
            alias: alias.clone(),
            kind: WorkerKind::Ssh {
                host: host.clone(),
                dir: Some(dir.clone()),
                identity_file: identity_file.clone(),
            },
        },
    );

    let token = match state.fleet.decoded_join_token() {
        Ok(t) => t,
        Err(e) => {
            if let Ok(mut inflight) = state.provisioning.write() {
                inflight.remove(&alias);
            }
            return Err(e.into());
        }
    };
    let opts = crate::provision::ProvisionOptions {
        host: host.clone(),
        name: Some(alias.clone()),
        at: Some(token.at.clone()),
        dir,
        repo: crate::build_info::REPO.to_owned(),
        service: false,
        identity_file,
        root: state.store_dir.clone(),
    };
    let log_bus = state.log_bus.clone();
    let events = state.events.clone();
    let conductor_id = state.conductor_id.clone();
    let provisioning = Arc::clone(&state.provisioning);
    let alias_bg = alias.clone();
    let host_bg = host.clone();

    emit_job_log(
        &state,
        LogLevel::Info,
        "worker.provision.start",
        Some(alias.clone()),
        None,
        None,
        format!("Provisioning @{alias} on {host}…"),
    );

    struct ProvisionGuard {
        set: Arc<RwLock<BTreeSet<String>>>,
        alias: String,
    }
    impl Drop for ProvisionGuard {
        fn drop(&mut self) {
            if let Ok(mut set) = self.set.write() {
                set.remove(&self.alias);
            }
        }
    }

    tokio::task::spawn_blocking(move || {
        let _guard = ProvisionGuard {
            set: provisioning,
            alias: alias_bg.clone(),
        };
        let mut emit_step = |step_msg: &str| {
            let step_rec = log_bus.emit(LogRecord {
                seq: 0,
                ts: String::new(),
                level: LogLevel::Info,
                source: LogSource::Conductor,
                worker_id: None,
                worker_alias: Some(alias_bg.clone()),
                conductor_id: Some(conductor_id.clone()),
                chapter: None,
                step: None,
                unit: None,
                kind: "worker.provision.step".to_owned(),
                message: format!("@{alias_bg}: {step_msg}"),
                meta: Value::Null,
            });
            let _ = events.send(ControlEvent::Log(step_rec));
        };
        let (level, kind, msg) =
            match crate::provision::provision_with_token_progress(&opts, &token, &mut emit_step) {
                Ok(report) => (LogLevel::Info, "worker.provision.ok", report),
                Err(e) => (
                    LogLevel::Error,
                    "worker.provision.fail",
                    format!("Provision @{alias_bg} ({host_bg}) failed: {e:#}"),
                ),
            };
        let rec = log_bus.emit(LogRecord {
            seq: 0,
            ts: String::new(),
            level,
            source: LogSource::Conductor,
            worker_id: None,
            worker_alias: Some(alias_bg),
            conductor_id: Some(conductor_id),
            chapter: None,
            step: None,
            unit: None,
            kind: kind.to_owned(),
            message: msg,
            meta: Value::Null,
        });
        let _ = events.send(ControlEvent::Log(rec));
    });

    Ok(Json(json!({ "ok": true, "alias": alias, "host": host })))
}

pub(super) async fn get_join_info(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> Json<crate::control::fleet_bridge::JoinInfo> {
    Json(state.fleet.join_info())
}

pub(super) async fn spawn_local_worker(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    if state
        .workers
        .read()
        .is_ok_and(|m| m.values().any(|w| w.alias == "local" && w.online))
    {
        return Ok(Json(json!({ "ok": true, "already_connected": true })));
    }
    let exe = std::env::current_exe().map_err(|e| ApiError::internal(format!("{e:#}")))?;
    let _ = upsert_configured_worker(
        &state.workspace_dir,
        ConfiguredWorker {
            alias: "local".to_owned(),
            kind: WorkerKind::Local,
        },
    );
    let log_path = state.workspace_dir.join("logs").join("worker-local.log");
    let _ = std::fs::create_dir_all(state.workspace_dir.join("logs"));
    let stderr_stdio = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log_path)
        .map(std::process::Stdio::from)
        .unwrap_or_else(|_| std::process::Stdio::null());

    let token = state.fleet.local_token().to_owned();
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--home")
        .arg(&state.store_dir)
        .arg("worker")
        .arg("join")
        .arg(&token)
        .arg("--name")
        .arg("local")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(stderr_stdio);
    let mut child = cmd
        .spawn()
        .map_err(|e| ApiError::internal(format!("spawning local worker: {e:#}")))?;
    let pid = child.id();
    if let Ok(mut slot) = state.local_worker_pid.write() {
        *slot = Some(pid);
    }
    emit_job_log(
        &state,
        LogLevel::Info,
        "worker.spawn.start",
        Some("local".to_owned()),
        None,
        None,
        format!("Starting @local (pid {pid})…"),
    );
    let bg = state.clone();
    tokio::task::spawn_blocking(move || {
        if let Ok(status) = child.wait() {
            let tail = std::fs::read_to_string(&log_path)
                .ok()
                .and_then(|s| s.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_owned));
            let msg = match tail {
                Some(line) => format!("@local exited ({status}): {line}"),
                None => format!("@local exited ({status})"),
            };
            let level = if status.success() {
                LogLevel::Info
            } else {
                LogLevel::Error
            };
            emit_job_log(
                &bg,
                level,
                "worker.spawn.exit",
                Some("local".to_owned()),
                None,
                None,
                msg,
            );
        }
    });
    Ok(Json(json!({ "ok": true, "pid": pid })))
}

pub(super) async fn get_workers(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> Json<Vec<WorkerSummary>> {
    let mut list: Vec<WorkerSummary> = state
        .workers
        .read()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    for worker in &mut list {
        let (active_jobs, active_step, active_tasks) =
            super::run::worker_active_tasks(&state, &worker.alias, &worker.worker_id);
        worker.active_jobs = active_jobs;
        worker.active_step = active_step;
        worker.active_tasks = active_tasks;
    }
    Json(list)
}

#[derive(Debug, Deserialize)]
pub(super) struct TokenRequest {
    #[serde(default = "default_scope")]
    scope: GrantScope,
    ttl_secs: Option<u64>,
}

fn default_scope() -> GrantScope {
    GrantScope::Read
}

pub(super) async fn mint_worker_token(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<TokenRequest>,
) -> ApiResult<Json<WorkerGrantResponse>> {
    let worker = {
        let map = state
            .workers
            .read()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        map.get(&key)
            .cloned()
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?
    };
    let ttl = req.ttl_secs.unwrap_or(DEFAULT_GRANT_TTL_SECS).clamp(30, 3600);
    let expires_at = grant::now_unix() + ttl;
    let claims = WorkerGrantClaims {
        conductor_id: state.conductor_id.clone(),
        worker_id: worker.worker_id.clone(),
        scope: req.scope,
        exp_unix: expires_at,
    };
    let token = grant::mint_grant(&state.join_secret, &claims)?;
    Ok(Json(WorkerGrantResponse {
        worker_url: worker.inspect_url.unwrap_or_default(),
        cert_pin: None,
        token,
        expires_at,
    }))
}

pub(super) async fn recheck_worker_relay(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<WorkerSummary>> {
    let worker = {
        let map = state
            .workers
            .read()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        map.get(&key)
            .cloned()
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?
    };
    let _ = state
        .fleet
        .send_to(&worker.worker_id, &protocol::Message::RecheckCapabilities);
    Ok(Json(worker))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct InstallEngineRequest {
    #[serde(default)]
    engine: Option<String>,
}

fn configured_engine(ws: &Workspace) -> Option<String> {
    match ws.settings().get("models.engine")? {
        Value::String(name) => Some(name.trim().to_owned()).filter(|name| !name.is_empty()),
        Value::Array(names) => names
            .iter()
            .filter_map(|name| name.as_str())
            .map(str::trim)
            .find(|name| !name.is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

fn engine_install_plan(
    origins: &std::path::Path,
    engine: &str,
) -> (bool, Option<crate::engine::WeightSource>) {
    let manifest = origins.join("engines").join(engine).join("model.lua");
    if let Ok(value) = crate::engine::manifest(&manifest) {
        let runtime = value
            .get("runtime")
            .cloned()
            .and_then(|runtime| {
                serde_json::from_value::<crate::engine::EngineRuntime>(runtime).ok()
            });
        let needs_bm_tts =
            runtime.is_some_and(|runtime| runtime.kind == crate::engine::RuntimeKind::Onnx);
        let source = value
            .get("source")
            .filter(|source| !source.is_null())
            .cloned()
            .and_then(|source| serde_json::from_value::<crate::engine::WeightSource>(source).ok());
        return (needs_bm_tts, source);
    }
    (matches!(engine, "chatterbox" | "vieneu" | "pocket"), None)
}

pub(super) async fn install_engine_relay(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<InstallEngineRequest>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let worker = {
        let map = state
            .workers
            .read()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        map.get(&key)
            .cloned()
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?
    };
    let requested = body
        .and_then(|Json(body)| body.engine)
        .map(|engine| engine.trim().to_owned())
        .filter(|engine| !engine.is_empty());
    let engine = match requested {
        Some(engine) => engine,
        None => {
            let ws = Workspace::open_dir(&state.workspace_dir)?;
            configured_engine(&ws).ok_or_else(|| ApiError::bad_request("engine is required"))?
        }
    };
    let origins = state.store_dir.join("origins");
    let (needs_bm_tts, source) = engine_install_plan(&origins, &engine);
    let release_tag = crate::build_info::release_tag();
    let sent = state.fleet.send_to(
        &worker.worker_id,
        &protocol::Message::InstallEngine {
            engine: engine.clone(),
            release_tag,
            needs_bm_tts,
            source,
        },
    );
    if !sent {
        return Err(ApiError::conflict(format!(
            "worker @{} is offline or not connected",
            worker.alias
        )));
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "worker_id": worker.worker_id,
            "alias": worker.alias,
            "engine": engine,
            "needs_bm_tts": needs_bm_tts,
        })),
    ))
}

pub(super) async fn drain_worker_relay(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<WorkerSummary>> {
    let updated = {
        let mut map = state
            .workers
            .write()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        let worker = map
            .get_mut(&key)
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?;
        worker.draining = !worker.draining;
        worker.clone()
    };
    state
        .fleet
        .set_peer_draining(&updated.worker_id, updated.draining);
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated.clone()));
    Ok(Json(updated))
}

pub(super) async fn connect_worker_relay(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let updated = {
        let mut map = state
            .workers
            .write()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        let worker = map
            .get_mut(&key)
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?;
        worker.online = true;
        worker.clone()
    };
    let ok = state.fleet.connect_worker(&updated.worker_id);
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated.clone()));
    emit_conductor_log(
        &state,
        LogLevel::Info,
        "worker.connect",
        format!("@{}: connected to fleet", updated.alias),
    );
    Ok(Json(json!({ "ok": ok, "worker": updated })))
}

pub(super) async fn disconnect_worker_relay(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let updated = {
        let mut map = state
            .workers
            .write()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        let worker = map
            .get_mut(&key)
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?;
        worker.online = false;
        worker.clone()
    };
    let ok = state.fleet.unlink_worker(&updated.worker_id);
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated.clone()));
    emit_conductor_log(
        &state,
        LogLevel::Info,
        "worker.disconnect",
        format!("@{}: disconnected (standby)", updated.alias),
    );
    Ok(Json(json!({ "ok": ok, "worker": updated })))
}

pub(super) async fn shutdown_worker_relay(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let worker = {
        let map = state
            .workers
            .read()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        map.get(&key)
            .cloned()
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?
    };
    let sent = state.fleet.disconnect_worker(&worker.worker_id, true);
    // Ensure the underlying worker process actually exits (handles older remote binaries too).
    let configured = read_configured_workers(&state.workspace_dir);
    if let Some(cw) = configured.into_iter().find(|c| c.alias == worker.alias) {
        match cw.kind {
            WorkerKind::Local => {
                let pid = state.local_worker_pid.write().ok().and_then(|mut s| s.take());
                if let Some(pid) = pid {
                    #[cfg(unix)]
                    let _ = std::process::Command::new("kill")
                        .arg(pid.to_string())
                        .status();
                }
            }
            WorkerKind::Ssh {
                host,
                dir,
                identity_file,
            } => {
                let dest = dir.unwrap_or_else(|| "~/bm-worker".to_owned());
                tokio::task::spawn_blocking(move || {
                    let mut cmd = std::process::Command::new("ssh");
                    cmd.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5"]);
                    if let Some(key) = identity_file {
                        cmd.args(["-i", &key]);
                    }
                    let dest = shell_path(&dest);
                    let script = format!(
                        "if [ -f {dest}/worker.pid ]; then kill $(cat {dest}/worker.pid) 2>/dev/null || true; rm -f {dest}/worker.pid; fi"
                    );
                    cmd.arg(&host).arg(script);
                    let _ = cmd.status();
                });
            }
        }
    }
    emit_conductor_log(
        &state,
        LogLevel::Info,
        "worker.shutdown",
        format!("@{}: shutdown requested", worker.alias),
    );
    Ok(Json(
        json!({ "ok": sent, "worker_id": worker.worker_id, "action": "shutdown" }),
    ))
}

pub(super) async fn update_worker_policy(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Json(patch): Json<WorkerPolicyPatch>,
) -> ApiResult<Json<WorkerSummary>> {
    let updated = {
        let mut map = state
            .workers
            .write()
            .map_err(|_| ApiError::internal("workers lock poisoned"))?;
        let key = find_worker_key(&map, &id)?;
        let worker = map
            .get_mut(&key)
            .ok_or_else(|| ApiError::not_found(format!("unknown worker {id}")))?;
        apply_policy_patch(worker, &patch);
        worker.clone()
    };
    let effective_order: Vec<String> = updated
        .priority_chain
        .entries
        .iter()
        .map(|e| e.step.clone())
        .collect();
    let effective_disabled: Vec<String> = updated
        .priority_chain
        .entries
        .iter()
        .filter(|e| e.state == bm_protocol::TaskState::Disabled)
        .map(|e| e.step.clone())
        .collect();
    state.fleet.update_peer_policy(
        &updated.worker_id,
        Some(effective_order),
        Some(effective_disabled),
        patch.max_jobs,
    );
    let _ = state.fleet.send_to(
        &updated.worker_id,
        &protocol::Message::SetWorkerPolicy {
            alias: patch.alias,
            priority_chain: patch.priority_chain,
            disabled_steps: patch.disabled_steps,
            max_jobs: patch.max_jobs,
            auto_off: patch.auto_off,
        },
    );
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated.clone()));
    Ok(Json(updated))
}

pub(in crate::control) fn apply_policy_patch(worker: &mut WorkerSummary, patch: &WorkerPolicyPatch) {
    if let Some(alias) = &patch.alias {
        worker.alias = alias.clone();
    }
    if let Some(order) = &patch.priority_chain {
        worker.priority_chain.reorder(order);
    }
    if let Some(disabled) = &patch.disabled_steps {
        for entry in &mut worker.priority_chain.entries {
            let is_off = disabled.iter().any(|s| s == &entry.step);
            if is_off {
                entry.state = bm_protocol::TaskState::Disabled;
            } else if entry.state == bm_protocol::TaskState::Disabled {
                entry.state = bm_protocol::TaskState::Active;
            }
        }
    }
    if let Some(max_jobs) = patch.max_jobs {
        worker.max_jobs = Some(max_jobs);
    }
    if let Some(auto_off) = &patch.auto_off {
        worker.auto_off = auto_off.clone();
    }
}

#[cfg(test)]
mod tests;
