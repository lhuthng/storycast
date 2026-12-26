//! Persistent per-workspace Inductor HTTP/JSON + SSE control server.

use super::fleet_bridge::FleetBridge;
use super::{bearer_token, media, sse_event, LogQuery, SseStream};
use anyhow::{Context, Result};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use bm_protocol::{
    ConfiguredWorker, ControlEvent, GrantScope, HealthResponse, InductorLock, LogLevel, LogRecord,
    LogSource, WorkerGrantClaims, WorkerGrantResponse, WorkerKind, WorkerPolicyPatch,
    WorkerSummary,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::cast_studio::{self, CharacterIndex};
use crate::fleet::{self, FleetEvent, RunControls, Timing};
use crate::grant;
use crate::logbus::LogBus;
use crate::paths::StorePaths;
use crate::protocol::{self, INTERFACE};
use crate::runner::schedule;
use crate::settings::Settings;
use crate::steps::StepId;
use crate::workspace::Workspace;

/// Default TTL for Inductor-minted Worker Grants (15 minutes).
const DEFAULT_GRANT_TTL_SECS: u64 = 15 * 60;

#[derive(Clone)]
struct InductorState {
    workspace_dir: PathBuf,
    store_dir: PathBuf,
    workspace_name: String,
    inductor_id: String,
    auth_token: String,
    join_secret: String,
    log_bus: LogBus,
    run_state: Arc<RwLock<String>>,
    run_active: Arc<AtomicBool>,
    run_pause: Arc<AtomicBool>,
    run_stop: Arc<AtomicBool>,
    workers: Arc<RwLock<BTreeMap<String, WorkerSummary>>>,
    local_worker_pid: Arc<RwLock<Option<u32>>>,
    provisioning: Arc<RwLock<BTreeSet<String>>>,
    character_index: Arc<RwLock<Option<CharacterIndex>>>,
    events: broadcast::Sender<ControlEvent>,
    fleet: Arc<FleetBridge>,
    shutdown_notify: Arc<tokio::sync::Notify>,
}

/// Builder/entry point for the persistent per-workspace Inductor HTTP+SSE server.
pub struct InductorServer {
    workspace_dir: PathBuf,
    _store_paths: StorePaths,
    join_secret: String,
    log_bus: LogBus,
}

/// Running handle for an `InductorServer`. Removes `.inductor.lock` on shutdown.
pub struct InductorHandle {
    addr: SocketAddr,
    auth_token: String,
    inductor_id: String,
    workspace_dir: PathBuf,
    state: InductorState,
    shutdown: Option<oneshot::Sender<()>>,
}

impl InductorHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    pub fn inductor_id(&self) -> &str {
        &self.inductor_id
    }

    pub fn log_bus(&self) -> &LogBus {
        &self.state.log_bus
    }

    /// Resolves when `POST /shutdown` asks this Inductor process to exit cleanly.
    pub async fn wait_for_shutdown(&self) {
        self.state.shutdown_notify.notified().await;
    }

    /// Registers or updates a worker in the Inductor's live roster and broadcasts
    /// an SSE `WorkerUpdated` event.
    pub fn upsert_worker(&self, summary: WorkerSummary) {
        if let Ok(mut map) = self.state.workers.write() {
            map.insert(summary.worker_id.clone(), summary.clone());
        }
        let _ = self.state.events.send(ControlEvent::WorkerUpdated(summary));
    }

    /// Emits a structured log record into both `LogBus` and the SSE stream.
    pub fn emit_log(&self, mut record: LogRecord) -> LogRecord {
        if record.inductor_id.is_none() {
            record.inductor_id = Some(self.inductor_id.clone());
        }
        let emitted = self.state.log_bus.emit(record);
        let _ = self.state.events.send(ControlEvent::Log(emitted.clone()));
        emitted
    }

    /// Gracefully stops the HTTP listener, fleet TLS bridge, and removes `.inductor.lock`.
    pub fn shutdown(mut self) {
        self.state.fleet.shutdown();
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        InductorLock::remove(&self.workspace_dir);
    }
}

impl Drop for InductorHandle {
    fn drop(&mut self) {
        self.state.fleet.shutdown();
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        InductorLock::remove(&self.workspace_dir);
    }
}

impl InductorServer {
    pub fn new(workspace_dir: PathBuf, store_paths: StorePaths, join_secret: String) -> Result<Self> {
        let log_bus = LogBus::open(workspace_dir.join("logs").join("inductor.jsonl"))?;
        Ok(Self {
            workspace_dir,
            _store_paths: store_paths,
            join_secret,
            log_bus,
        })
    }

    /// Binds to `bind_addr` (e.g. `"127.0.0.1:0"`), writes `.inductor.lock`, and
    /// spawns the `axum` server on the current Tokio runtime.
    pub async fn bind(self, bind_addr: &str) -> Result<InductorHandle> {
        // Single-instance guard: 1 workspace = 1 live Inductor.
        if let Ok(existing) = InductorLock::read(&self.workspace_dir) {
            if existing.pid != std::process::id() && is_pid_alive(existing.pid) {
                anyhow::bail!(
                    "inductor already running for this workspace (pid {}, port {})",
                    existing.pid,
                    existing.port
                );
            }
            InductorLock::remove(&self.workspace_dir);
        }
        let ws = Workspace::open_dir(&self.workspace_dir)?;
        let workspace_name = ws.name().to_owned();
        let auth_token = protocol::new_secret();
        let inductor_id = format!("ind_{}", &protocol::new_secret()[..12]);
        let (events, _) = broadcast::channel(1024);
        let workers = Arc::new(RwLock::new(BTreeMap::new()));
        let fleet = FleetBridge::start(
            inductor_id.clone(),
            self.join_secret.clone(),
            Arc::clone(&workers),
            events.clone(),
            self.log_bus.clone(),
        )?;

        let state = InductorState {
            workspace_dir: self.workspace_dir.clone(),
            store_dir: self._store_paths.store_dir.clone(),
            workspace_name: workspace_name.clone(),
            inductor_id: inductor_id.clone(),
            auth_token: auth_token.clone(),
            join_secret: self.join_secret,
            log_bus: self.log_bus,
            run_state: Arc::new(RwLock::new("idle".to_owned())),
            run_active: Arc::new(AtomicBool::new(false)),
            run_pause: Arc::new(AtomicBool::new(false)),
            run_stop: Arc::new(AtomicBool::new(false)),
            workers,
            local_worker_pid: Arc::new(RwLock::new(None)),
            provisioning: Arc::new(RwLock::new(BTreeSet::new())),
            character_index: Arc::new(RwLock::new(None)),
            events,
            fleet,
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
        };

        let listener = TcpListener::bind(bind_addr)
            .await
            .with_context(|| format!("binding inductor control server on {bind_addr}"))?;
        let addr = listener.local_addr()?;

        let lock = InductorLock {
            pid: std::process::id(),
            port: addr.port(),
            auth_token: auth_token.clone(),
            interface: INTERFACE,
            version: crate::build_info::VERSION.to_owned(),
            git_sha: crate::build_info::GIT_SHA.to_owned(),
            workspace: workspace_name,
        };
        lock.write(&self.workspace_dir)?;

        let router = Router::new()
            .route("/health", get(health))
            .route("/workspace", get(get_workspace))
            .route("/settings", get(get_settings).patch(patch_settings))
            .route("/chapters", get(get_chapters))
            .route("/chapters/{id}/retry", post(retry_chapter))
            .route("/voices", get(get_voices))
            .route("/scripts", get(get_scripts))
            .route("/characters", get(get_characters))
            .route("/characters/{id}/segments", get(get_character_segments))
            .route("/characters/{id}/voice", post(replace_character_voice))
            .route("/characters/merge", post(merge_characters))
            .route("/registry/packs", get(get_registry_packs))
            .route("/join", get(get_join_info))
            .route("/workers", get(get_workers))
            .route(
                "/workers/configured",
                get(get_configured_workers).post(save_configured_worker),
            )
            .route(
                "/workers/configured/{alias}",
                delete(delete_configured_worker),
            )
            .route("/workers/local", post(spawn_local_worker))
            .route("/workers/provision", post(provision_ssh_worker))
            .route("/workers/{id}/token", post(mint_worker_token))
            .route("/workers/{id}/policy", post(update_worker_policy))
            .route("/workers/{id}/recheck", post(recheck_worker_relay))
            .route("/workers/{id}/drain", post(drain_worker_relay))
            .route("/workers/{id}/connect", post(connect_worker_relay))
            .route("/workers/{id}/disconnect", post(disconnect_worker_relay))
            .route("/workers/{id}/shutdown", post(shutdown_worker_relay))
            .route("/logs", get(get_logs))
            .route("/events", get(events_sse))
            .route("/media/blob/{kind}/{hash}", get(get_media_blob))
            .route("/pause", post(pause_run))
            .route("/resume", post(resume_run))
            .route("/stop", post(stop_run))
            .route("/shutdown", post(shutdown_inductor))
            .with_state(state.clone());

        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });

        Ok(InductorHandle {
            addr,
            auth_token,
            inductor_id,
            workspace_dir: self.workspace_dir,
            state,
            shutdown: Some(tx),
        })
    }
}

#[allow(clippy::result_large_err)]
fn require_auth(state: &InductorState, headers: &HeaderMap) -> Result<(), Response> {
    let Some(token) = bearer_token(headers) else {
        return Err((StatusCode::UNAUTHORIZED, "missing bearer token").into_response());
    };
    if !protocol::secret_matches(token, &state.auth_token) {
        return Err((StatusCode::UNAUTHORIZED, "invalid bearer token").into_response());
    }
    Ok(())
}

async fn health(State(state): State<InductorState>) -> Json<HealthResponse> {
    let run_state = state
        .run_state
        .read()
        .map(|s| s.clone())
        .unwrap_or_else(|_| "unknown".to_owned());
    Json(HealthResponse {
        ok: true,
        role: "inductor".to_owned(),
        version: crate::build_info::VERSION.to_owned(),
        git_sha: crate::build_info::GIT_SHA.to_owned(),
        interface: INTERFACE,
        workspace: Some(state.workspace_name.clone()),
        state: run_state,
    })
}

async fn get_workspace(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => {
            let descriptor = bm_protocol::find_descriptor(&state.workspace_dir)
                .and_then(|p| bm_protocol::WorkspaceDescriptor::read(&p).ok());
            Json(json!({
                "name": ws.name(),
                "dir": ws.dir(),
                "inductor_id": state.inductor_id,
                "descriptor": descriptor,
                "settings": ws.settings().to_json(),
            }))
            .into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn get_settings(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => Json(ws.settings().to_json()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn patch_settings(
    State(state): State<InductorState>,
    headers: HeaderMap,
    Json(patch): Json<Value>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let Some(obj) = patch.as_object() else {
        return (StatusCode::BAD_REQUEST, "patch must be a JSON object").into_response();
    };
    let mut ws = match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => ws,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    let mut settings: Settings = ws.settings().clone();
    for (k, v) in obj {
        if let Err(e) = settings.set(k, v.clone()) {
            return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response();
        }
    }
    if let Err(e) = ws.set_settings(settings.clone()) {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response();
    }
    Json(settings.to_json()).into_response()
}

async fn get_chapters(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let ws = match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => ws,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    let book = match ws.tree() {
        Ok(book) => book,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    let ledger = ws.ledger();
    // Map each chapter ID to its reading-order ordinal and enclosing volume/section label.
    let mut ordinal_map: BTreeMap<crate::ids::ChapterId, (usize, Option<String>)> = BTreeMap::new();
    let mut next_ord = 1usize;
    fn index_tree(
        nodes: &[crate::book::Node],
        current_group: Option<&str>,
        next_ord: &mut usize,
        out: &mut BTreeMap<crate::ids::ChapterId, (usize, Option<String>)>,
    ) {
        for node in nodes {
            match node.id {
                crate::book::NodeId::Volume { n } => {
                    let label = if node.title.is_empty() {
                        format!("Volume {n}")
                    } else {
                        node.title.clone()
                    };
                    index_tree(&node.children, Some(&label), next_ord, out);
                }
                crate::book::NodeId::Section { n } => {
                    let label = if node.title.is_empty() {
                        format!("Section {n}")
                    } else {
                        node.title.clone()
                    };
                    index_tree(&node.children, Some(&label), next_ord, out);
                }
                crate::book::NodeId::Chapter { id } => {
                    out.insert(id, (*next_ord, current_group.map(str::to_owned)));
                    *next_ord += 1;
                }
            }
        }
    }
    index_tree(&book.tree, None, &mut next_ord, &mut ordinal_map);

    let chapters: Vec<Value> = book
        .chapters()
        .into_iter()
        .enumerate()
        .map(|(idx, id)| {
            let title = book
                .find(crate::book::NodeId::Chapter { id })
                .map(|n| n.title.as_str())
                .unwrap_or("");
            let (ordinal, group) = ordinal_map
                .get(&id)
                .cloned()
                .unwrap_or((idx + 1, None));
            let unit = crate::ids::Unit::Chapter { id };
            let crawled = ledger.current("SourceText", &unit).is_some()
                || ledger.current("ChapterText", &unit).is_some();
            let digested = ledger.current("Script", &unit).is_some();
            let mixed_audio = ws
                .get::<crate::contracts::ChapterAudio>(&unit, Some(StepId::MergeMix))
                .ok()
                .flatten()
                .or_else(|| {
                    ws.get::<crate::contracts::ChapterAudio>(&unit, None)
                        .ok()
                        .flatten()
                });
            let mixed = mixed_audio.is_some();
            let audio_hash = mixed_audio.as_ref().map(|a| a.audio.hash.to_string());
            let duration = mixed_audio.as_ref().map(|a| a.duration);
            let spoken = mixed || ledger.current("TakeSpec", &unit).is_some();
            let status = if mixed {
                "done"
            } else if spoken || digested || crawled {
                "in_progress"
            } else {
                "pending"
            };
            json!({
                "id": id.to_string(),
                "ordinal": ordinal,
                "title": title,
                "group": group,
                "crawled": crawled,
                "digested": digested,
                "spoken": spoken,
                "mixed": mixed,
                "audio_hash": audio_hash,
                "duration": duration,
                "status": status,
            })
        })
        .collect();
    Json(json!({ "chapters": chapters })).into_response()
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

async fn get_configured_workers(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    Json(read_configured_workers(&state.workspace_dir)).into_response()
}

async fn save_configured_worker(
    State(state): State<InductorState>,
    headers: HeaderMap,
    Json(entry): Json<ConfiguredWorker>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    if entry.alias.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "worker alias is required").into_response();
    }
    match upsert_configured_worker(&state.workspace_dir, entry) {
        Ok(list) => Json(list).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn delete_configured_worker(
    State(state): State<InductorState>,
    AxumPath(alias): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let Ok(mut ws) = Workspace::open_dir(&state.workspace_dir) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut list = read_configured_workers(&state.workspace_dir);
    list.retain(|w| w.alias != alias);
    let mut settings = ws.settings().clone();
    if let Ok(val) = serde_json::to_value(&list) {
        if settings.set("workers", val).is_ok() {
            let _ = ws.set_settings(settings);
        }
    }
    Json(list).into_response()
}

#[derive(Debug, Deserialize)]
struct ProvisionRequest {
    host: String,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    identity_file: Option<String>,
}

async fn provision_ssh_worker(
    State(state): State<InductorState>,
    headers: HeaderMap,
    Json(req): Json<ProvisionRequest>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let host = req.host.trim().to_owned();
    if host.is_empty() {
        return (StatusCode::BAD_REQUEST, "host (user@host) is required").into_response();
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

    // Guard against duplicate in-flight provisions for the same alias.
    {
        let Ok(mut inflight) = state.provisioning.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        if !inflight.insert(alias.clone()) {
            return (
                StatusCode::CONFLICT,
                format!("@{alias} is already provisioning"),
            )
                .into_response();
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
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response();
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
    let inductor_id = state.inductor_id.clone();
    let provisioning = Arc::clone(&state.provisioning);
    let alias_bg = alias.clone();
    let host_bg = host.clone();

    let started = log_bus.emit(LogRecord {
        seq: 0,
        ts: String::new(),
        level: LogLevel::Info,
        source: LogSource::Inductor,
        worker_id: None,
        worker_alias: Some(alias.clone()),
        inductor_id: Some(inductor_id.clone()),
        chapter: None,
        step: None,
        unit: None,
        kind: "worker.provision.start".to_owned(),
        message: format!("Provisioning @{alias} on {host}…"),
        meta: Value::Null,
    });
    let _ = events.send(ControlEvent::Log(started));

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
                source: LogSource::Inductor,
                worker_id: None,
                worker_alias: Some(alias_bg.clone()),
                inductor_id: Some(inductor_id.clone()),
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
            source: LogSource::Inductor,
            worker_id: None,
            worker_alias: Some(alias_bg),
            inductor_id: Some(inductor_id),
            chapter: None,
            step: None,
            unit: None,
            kind: kind.to_owned(),
            message: msg,
            meta: Value::Null,
        });
        let _ = events.send(ControlEvent::Log(rec));
    });

    Json(json!({ "ok": true, "alias": alias, "host": host })).into_response()
}

async fn get_join_info(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    Json(state.fleet.join_info()).into_response()
}

async fn spawn_local_worker(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    if state
        .workers
        .read()
        .is_ok_and(|m| m.values().any(|w| w.alias == "local" && w.online))
    {
        return Json(json!({ "ok": true, "already_connected": true })).into_response();
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    let _ = upsert_configured_worker(
        &state.workspace_dir,
        ConfiguredWorker {
            alias: "local".to_owned(),
            kind: WorkerKind::Local,
        },
    );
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
        .stderr(std::process::Stdio::null());
    match cmd.spawn() {
        Ok(child) => {
            let pid = child.id();
            if let Ok(mut slot) = state.local_worker_pid.write() {
                *slot = Some(pid);
            }
            Json(json!({ "ok": true, "pid": pid })).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("spawning local worker: {e:#}"),
        )
            .into_response(),
    }
}

async fn get_workers(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let list: Vec<WorkerSummary> = state
        .workers
        .read()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    Json(list).into_response()
}

#[derive(Debug, Deserialize)]
struct TokenRequest {
    #[serde(default = "default_scope")]
    scope: GrantScope,
    ttl_secs: Option<u64>,
}

fn default_scope() -> GrantScope {
    GrantScope::Read
}

async fn mint_worker_token(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<TokenRequest>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let worker = state.workers.read().ok().and_then(|map| {
        map.get(&id)
            .or_else(|| map.values().find(|w| w.alias == id))
            .cloned()
    });
    let Some(worker) = worker else {
        return (StatusCode::NOT_FOUND, format!("unknown worker {id}")).into_response();
    };
    let ttl = req.ttl_secs.unwrap_or(DEFAULT_GRANT_TTL_SECS).clamp(30, 3600);
    let expires_at = grant::now_unix() + ttl;
    let claims = WorkerGrantClaims {
        inductor_id: state.inductor_id.clone(),
        worker_id: worker.worker_id.clone(),
        scope: req.scope,
        exp_unix: expires_at,
    };
    let token = match grant::mint_grant(&state.join_secret, &claims) {
        Ok(t) => t,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    Json(WorkerGrantResponse {
        worker_url: worker.inspect_url.unwrap_or_default(),
        cert_pin: None,
        token,
        expires_at,
    })
    .into_response()
}

async fn recheck_worker_relay(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let worker = {
        let Ok(map) = state.workers.read() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        map.get(&id)
            .or_else(|| map.values().find(|w| w.alias == id))
            .cloned()
    };
    let Some(worker) = worker else {
        return (StatusCode::NOT_FOUND, format!("unknown worker {id}")).into_response();
    };
    let _ = state
        .fleet
        .send_to(&worker.worker_id, &protocol::Message::RecheckCapabilities);
    Json(worker).into_response()
}

async fn drain_worker_relay(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let updated = {
        let Ok(mut map) = state.workers.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let key = map
            .get(&id)
            .map(|w| w.worker_id.clone())
            .or_else(|| map.values().find(|w| w.alias == id).map(|w| w.worker_id.clone()));
        let Some(key) = key else {
            return (StatusCode::NOT_FOUND, format!("unknown worker {id}")).into_response();
        };
        let Some(worker) = map.get_mut(&key) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        worker.draining = !worker.draining;
        worker.clone()
    };
    state
        .fleet
        .set_peer_draining(&updated.worker_id, updated.draining);
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated.clone()));
    Json(updated).into_response()
}

async fn connect_worker_relay(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let updated = {
        let Ok(mut map) = state.workers.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let key = map
            .get(&id)
            .map(|w| w.worker_id.clone())
            .or_else(|| map.values().find(|w| w.alias == id).map(|w| w.worker_id.clone()));
        let Some(key) = key else {
            return (StatusCode::NOT_FOUND, format!("unknown worker {id}")).into_response();
        };
        let Some(worker) = map.get_mut(&key) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        worker.online = true;
        worker.clone()
    };
    let ok = state.fleet.connect_worker(&updated.worker_id);
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated.clone()));
    emit_inductor_log(
        &state,
        LogLevel::Info,
        "worker.connect",
        format!("@{}: connected to fleet", updated.alias),
    );
    Json(json!({ "ok": ok, "worker": updated })).into_response()
}

async fn disconnect_worker_relay(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let updated = {
        let Ok(mut map) = state.workers.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let key = map
            .get(&id)
            .map(|w| w.worker_id.clone())
            .or_else(|| map.values().find(|w| w.alias == id).map(|w| w.worker_id.clone()));
        let Some(key) = key else {
            return (StatusCode::NOT_FOUND, format!("unknown worker {id}")).into_response();
        };
        let Some(worker) = map.get_mut(&key) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        worker.online = false;
        worker.clone()
    };
    let ok = state.fleet.unlink_worker(&updated.worker_id);
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated.clone()));
    emit_inductor_log(
        &state,
        LogLevel::Info,
        "worker.disconnect",
        format!("@{}: disconnected (standby)", updated.alias),
    );
    Json(json!({ "ok": ok, "worker": updated })).into_response()
}

async fn shutdown_worker_relay(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let worker = state.workers.read().ok().and_then(|map| {
        map.get(&id)
            .or_else(|| map.values().find(|w| w.alias == id))
            .cloned()
    });
    let Some(worker) = worker else {
        return (StatusCode::NOT_FOUND, format!("unknown worker {id}")).into_response();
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
                    let script = format!(
                        "if [ -f {dest}/worker.pid ]; then kill $(cat {dest}/worker.pid) 2>/dev/null || true; rm -f {dest}/worker.pid; fi"
                    );
                    cmd.arg(&host).arg(script);
                    let _ = cmd.status();
                });
            }
        }
    }
    emit_inductor_log(
        &state,
        LogLevel::Info,
        "worker.shutdown",
        format!("@{}: shutdown requested", worker.alias),
    );
    Json(json!({ "ok": sent, "worker_id": worker.worker_id, "action": "shutdown" })).into_response()
}

async fn update_worker_policy(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(patch): Json<WorkerPolicyPatch>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let updated = {
        let Ok(mut map) = state.workers.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let key = if map.contains_key(&id) {
            Some(id.clone())
        } else {
            map.values()
                .find(|w| w.alias == id)
                .map(|w| w.worker_id.clone())
        };
        let Some(key) = key else {
            return (StatusCode::NOT_FOUND, format!("unknown worker {id}")).into_response();
        };
        let Some(worker) = map.get_mut(&key) else {
            return StatusCode::NOT_FOUND.into_response();
        };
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
    Json(updated).into_response()
}

pub(super) fn apply_policy_patch(worker: &mut WorkerSummary, patch: &WorkerPolicyPatch) {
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

async fn get_logs(
    State(state): State<InductorState>,
    headers: HeaderMap,
    Query(query): Query<LogQuery>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let filter = query.into_filter(None);
    Json(state.log_bus.query(&filter)).into_response()
}

async fn events_sse(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let mut rx = state.events.subscribe();
    let (tx, out_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let Some(sse) = sse_event(&ev) {
                if tx.send(Ok(sse)).is_err() {
                    break;
                }
            }
        }
    });
    Sse::new(SseStream(out_rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn get_media_blob(
    State(state): State<InductorState>,
    AxumPath((kind, hash)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let ws = match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => ws,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    media::serve_blob_range(ws.store(), &kind, &hash, &headers)
}

async fn pause_run(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    state.run_pause.store(true, Ordering::SeqCst);
    set_run_state_inner(&state, "paused");
    Json(json!({ "state": "paused" })).into_response()
}

async fn resume_run(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    state.run_pause.store(false, Ordering::SeqCst);
    state.run_stop.store(false, Ordering::SeqCst);

    // If a run thread is already active (e.g. paused), just unpause it.
    if state
        .run_active
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        set_run_state_inner(&state, "running");
        return Json(json!({ "state": "running" })).into_response();
    }

    set_run_state_inner(&state, "running");
    let bg = state.clone();
    std::thread::Builder::new()
        .name("inductor-run".to_owned())
        .spawn(move || {
            struct RunGuard(InductorState);
            impl Drop for RunGuard {
                fn drop(&mut self) {
                    self.0.fleet.detach_run();
                    self.0.run_active.store(false, Ordering::SeqCst);
                    self.0.run_pause.store(false, Ordering::SeqCst);
                    self.0.run_stop.store(false, Ordering::SeqCst);
                    invalidate_character_index(&self.0);
                    set_run_state_inner(&self.0, "idle");
                }
            }
            let _guard = RunGuard(bg.clone());

            let store = StorePaths::new(&bg.store_dir);
            let open_res = schedule::open_dir(&bg.workspace_dir, &store.library, &store.origins);
            let (mut ws, chain) = match open_res {
                Ok(pair) => pair,
                Err(e) => {
                    emit_inductor_log(
                        &bg,
                        LogLevel::Error,
                        "run.fail",
                        format!("Failed to open workspace/chain: {e:#}"),
                    );
                    return;
                }
            };
            emit_inductor_log(
                &bg,
                LogLevel::Info,
                "run.plan",
                "Planning pipeline…".to_owned(),
            );
            let plan = match schedule::plan(&ws, &chain, None, None, StepId::MergeMix) {
                Ok(p) => p,
                Err(e) => {
                    emit_inductor_log(
                        &bg,
                        LogLevel::Error,
                        "run.fail",
                        format!("Failed to build plan: {e:#}"),
                    );
                    return;
                }
            };
            emit_inductor_log(
                &bg,
                LogLevel::Info,
                "run.plan.ok",
                format!(
                    "Planned {} jobs across {} chapters",
                    plan.jobs.len(),
                    plan.chapters.len()
                ),
            );
            let ordinals: BTreeMap<crate::ids::ChapterId, usize> = ws
                .tree()
                .map(|book| {
                    book.chapters()
                        .into_iter()
                        .enumerate()
                        .map(|(i, id)| (id, i + 1))
                        .collect()
                })
                .unwrap_or_default();
            let (initial_workers, bridge_rx) = bg.fleet.attach_run();
            let obs_state = bg.clone();
            let controls = RunControls {
                pause: Arc::clone(&bg.run_pause),
                stop: Arc::clone(&bg.run_stop),
                on_event: Some(Box::new(move |ev: FleetEvent| match ev {
                    FleetEvent::Started { worker, unit, step } => {
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        // Broadcast live job start to SSE for Fleet/Pipeline animations
                        // without writing noisy start lines to inductor.jsonl.
                        let _ = obs_state.events.send(ControlEvent::Log(LogRecord {
                            seq: 0,
                            ts: String::new(),
                            level: LogLevel::Info,
                            source: LogSource::Inductor,
                            worker_id: None,
                            worker_alias: Some(worker),
                            inductor_id: Some(obs_state.inductor_id.clone()),
                            chapter: chapter_ref,
                            step: Some(step.to_string()),
                            unit: None,
                            kind: "job.run".to_owned(),
                            message: String::new(),
                            meta: Value::Null,
                        }));
                    }
                    FleetEvent::Ok {
                        worker,
                        unit,
                        step,
                        took_secs,
                    } => {
                        if matches!(
                            step,
                            StepId::DigestAssemble | StepId::RenderCast | StepId::MergeMix
                        ) {
                            invalidate_character_index(&obs_state);
                        }
                        let label = format_unit_label(&unit, &ordinals);
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        emit_job_log(
                            &obs_state,
                            LogLevel::Info,
                            "job.ok",
                            Some(worker.clone()),
                            chapter_ref,
                            Some(step.to_string()),
                            format!("@{worker} · {step} · {label} ({took_secs:.1}s)"),
                        );
                    }
                    FleetEvent::Jump {
                        worker,
                        unit,
                        step,
                        to,
                        took_secs,
                    } => {
                        let label = format_unit_label(&unit, &ordinals);
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        emit_job_log(
                            &obs_state,
                            LogLevel::Info,
                            "job.jump",
                            Some(worker.clone()),
                            chapter_ref,
                            Some(step.to_string()),
                            format!("@{worker} · {step} → {to} · {label} ({took_secs:.1}s)"),
                        );
                    }
                    FleetEvent::Fail {
                        worker,
                        unit,
                        step,
                        code,
                        why,
                        fatal,
                    } => {
                        let kind = if fatal { "job.stop" } else { "job.fail" };
                        let label = format_unit_label(&unit, &ordinals);
                        let short_why = shorten_failure_reason(&code, &why);
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        emit_job_log(
                            &obs_state,
                            LogLevel::Error,
                            kind,
                            Some(worker.clone()),
                            chapter_ref,
                            Some(step.to_string()),
                            format!("@{worker} · {step} · {label}: {short_why}"),
                        );
                    }
                })),
            };
            match fleet::go_with_bridge(
                &mut ws,
                &chain,
                &plan,
                &Timing::default(),
                false,
                initial_workers,
                bridge_rx,
                controls,
            ) {
                Ok(report) => {
                    let msg = format!(
                        "Run finished: {} ran, {} failed{}",
                        report.ran,
                        report.failed.len(),
                        report
                            .stopped_by
                            .as_deref()
                            .map(|s| format!(" (stopped by {s})"))
                            .unwrap_or_default()
                    );
                    emit_inductor_log(&bg, LogLevel::Info, "run.done", msg);
                }
                Err(e) => {
                    emit_inductor_log(
                        &bg,
                        LogLevel::Error,
                        "run.fail",
                        format!("Run failed: {e:#}"),
                    );
                }
            }
        })
        .ok();

    Json(json!({ "state": "running" })).into_response()
}

async fn stop_run(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    state.run_pause.store(false, Ordering::SeqCst);
    state.run_stop.store(true, Ordering::SeqCst);
    let next = if state.run_active.load(Ordering::SeqCst) {
        "stopping"
    } else {
        "idle"
    };
    set_run_state_inner(&state, next);
    Json(json!({ "state": next })).into_response()
}

#[derive(Debug, Default, Deserialize)]
struct ShutdownRequest {
    #[serde(default)]
    shutdown_workers: bool,
}

async fn shutdown_inductor(
    State(state): State<InductorState>,
    headers: HeaderMap,
    body: Option<Json<ShutdownRequest>>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let shutdown_workers = body.is_some_and(|Json(r)| r.shutdown_workers);
    // Stop any running pipeline cleanly first so in-flight jobs cancel and ledger flushes.
    state.run_pause.store(false, Ordering::SeqCst);
    state.run_stop.store(true, Ordering::SeqCst);
    set_run_state_inner(&state, "stopping");
    let bg = state.clone();
    tokio::spawn(async move {
        for _ in 0..30 {
            if !bg.run_active.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        bg.fleet.shutdown_with_workers(shutdown_workers);
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        bg.shutdown_notify.notify_waiters();
    });
    Json(json!({ "ok": true, "shutdown_workers": shutdown_workers })).into_response()
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

fn set_run_state_inner(state: &InductorState, next: &str) {
    if let Ok(mut cur) = state.run_state.write() {
        *cur = next.to_owned();
    }
    let _ = state.events.send(ControlEvent::RunState {
        state: next.to_owned(),
    });
    emit_inductor_log(
        state,
        LogLevel::Info,
        "run.state",
        format!("inductor state -> {next}"),
    );
}

fn format_unit_label(
    unit: &crate::ids::Unit,
    ordinals: &BTreeMap<crate::ids::ChapterId, usize>,
) -> String {
    match unit {
        crate::ids::Unit::Book => "book".to_owned(),
        crate::ids::Unit::Chapter { id } => ordinals
            .get(id)
            .map_or_else(|| "chapter".to_owned(), |n| format!("#{n}")),
        crate::ids::Unit::Part { id } => ordinals
            .get(&id.chapter)
            .map_or_else(|| format!("p{}", id.index), |n| format!("#{n} · p{}", id.index)),
        crate::ids::Unit::Take { id } => {
            let ch = ordinals
                .get(&id.chapter())
                .map_or_else(|| "ch".to_owned(), |n| format!("#{n}"));
            match id {
                crate::ids::TakeId::Title { .. } => format!("{ch} · title"),
                crate::ids::TakeId::Line { line, .. } => format!("{ch} · line {}", line.n),
                crate::ids::TakeId::Sound { cue, .. } => format!("{ch} · cue {cue}"),
            }
        }
    }
}

fn shorten_failure_reason(code: &str, why: &str) -> String {
    if code == "rate_limited" {
        if let Some(pos) = why.find("Retry in ") {
            let tail = &why[pos..];
            let end = tail.find('.').unwrap_or(tail.len());
            return format!("Rate limited ({})", &tail[..end]);
        }
        return "Rate limited (HTTP 429)".to_owned();
    }
    if why.contains("bm-tts") && why.contains("not found") {
        return "Missing bm-tts binary".to_owned();
    }
    let first_line = why.lines().next().unwrap_or(why).trim();
    if first_line.len() > 80 {
        let mut s = first_line[..80].to_owned();
        s.push('…');
        s
    } else if first_line.is_empty() {
        code.to_owned()
    } else {
        first_line.to_owned()
    }
}

fn emit_job_log(
    state: &InductorState,
    level: LogLevel,
    kind: &str,
    worker_alias: Option<String>,
    chapter: Option<bm_protocol::ChapterRef>,
    step: Option<String>,
    message: String,
) {
    let rec = state.log_bus.emit(LogRecord {
        seq: 0,
        ts: String::new(),
        level,
        source: LogSource::Inductor,
        worker_id: None,
        worker_alias,
        inductor_id: Some(state.inductor_id.clone()),
        chapter,
        step,
        unit: None,
        kind: kind.to_owned(),
        message,
        meta: Value::Null,
    });
    let _ = state.events.send(ControlEvent::Log(rec));
}

fn emit_inductor_log(state: &InductorState, level: LogLevel, kind: &str, message: String) {
    emit_job_log(state, level, kind, None, None, None, message);
}

#[derive(Debug, Default, Deserialize)]
struct SegmentQuery {
    #[serde(default)]
    cursor: usize,
    #[serde(default = "default_segment_limit")]
    limit: usize,
}

fn default_segment_limit() -> usize {
    50
}

#[derive(Debug, Deserialize)]
struct VoiceReplaceRequest {
    voice: String,
    #[serde(default = "default_pinned")]
    pinned: bool,
    #[serde(default)]
    dry_run: bool,
}

fn default_pinned() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct CharacterMergeRequest {
    from: String,
    into: String,
    #[serde(default)]
    dry_run: bool,
}

fn get_or_build_character_index(state: &InductorState) -> Result<CharacterIndex> {
    if let Ok(guard) = state.character_index.read() {
        if let Some(idx) = guard.as_ref() {
            return Ok(idx.clone());
        }
    }
    let ws = Workspace::open_dir(&state.workspace_dir)?;
    let built = CharacterIndex::build(&ws)?;
    if let Ok(mut guard) = state.character_index.write() {
        *guard = Some(built.clone());
    }
    Ok(built)
}

fn invalidate_character_index(state: &InductorState) {
    if let Ok(mut guard) = state.character_index.write() {
        *guard = None;
    }
}

async fn get_characters(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    match get_or_build_character_index(&state) {
        Ok(idx) => Json(idx.characters()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn get_character_segments(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(q): Query<SegmentQuery>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    match get_or_build_character_index(&state) {
        Ok(idx) => Json(idx.segments(&id, q.cursor, q.limit)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn replace_character_voice(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<VoiceReplaceRequest>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let mut ws = match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => ws,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    if req.dry_run {
        return match CharacterIndex::build(&ws) {
            Ok(idx) => Json(idx.impact_for(&id)).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
        };
    }
    match cast_studio::apply_voice_replace(&mut ws, &id, &req.voice, req.pinned) {
        Ok(impact) => {
            invalidate_character_index(&state);
            Json(impact).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn merge_characters(
    State(state): State<InductorState>,
    headers: HeaderMap,
    Json(req): Json<CharacterMergeRequest>,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let mut ws = match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => ws,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    if req.dry_run {
        let idx = match CharacterIndex::build(&ws) {
            Ok(idx) => idx,
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
        };
        return match cast_studio::preview_character_merge(&idx, &req.from, &req.into) {
            Ok(impact) => Json(impact).into_response(),
            Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        };
    }
    match cast_studio::apply_character_merge(&mut ws, &req.from, &req.into) {
        Ok(impact) => {
            invalidate_character_index(&state);
            Json(impact).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn retry_chapter(
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    emit_inductor_log(
        &state,
        LogLevel::Info,
        "chapter.retry",
        format!("Retrying chapter {id}"),
    );
    // If idle, kick off a run so the chapter is re-attempted.
    if !state.run_active.load(Ordering::SeqCst) {
        return resume_run(State(state), headers).await;
    }
    Json(json!({ "ok": true, "state": "running" })).into_response()
}

async fn get_voices(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let store = StorePaths::new(&state.store_dir);
    let voices_root = store.origins.join("voices");
    let mut voices: Vec<String> = Vec::new();
    let configured_packs: Vec<String> = Workspace::open_dir(&state.workspace_dir)
        .ok()
        .and_then(|ws| {
            ws.settings()
                .get("casting.voice_packs")
                .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
        })
        .unwrap_or_default();

    let pack_dirs: Vec<String> = if !configured_packs.is_empty() {
        configured_packs
    } else if let Ok(rd) = std::fs::read_dir(&voices_root) {
        rd.filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    } else {
        Vec::new()
    };

    for pack in pack_dirs {
        let pack_dir = voices_root.join(&pack);
        let Ok(rd) = std::fs::read_dir(&pack_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                    if matches!(ext, "wav" | "mp3" | "ogg" | "flac" | "json") {
                        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            if stem != "manifest" && stem != "pack" {
                                let name = format!("{pack}/{stem}");
                                if !voices.contains(&name) {
                                    voices.push(name);
                                }
                            }
                        }
                    }
                }
            } else if p.is_dir() {
                if let Some(sub) = p.file_name().and_then(|s| s.to_str()) {
                    if !sub.starts_with('.') {
                        let name = format!("{pack}/{sub}");
                        if !voices.contains(&name) {
                            voices.push(name);
                        }
                    }
                }
            }
        }
    }
    voices.sort();
    Json(json!({ "voices": voices })).into_response()
}

async fn get_scripts(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let store = StorePaths::new(&state.store_dir);
    let mut items: Vec<Value> = Vec::new();
    if let Ok((_ws, chain)) =
        schedule::open_dir(&state.workspace_dir, &store.library, &store.origins)
    {
        for pkg in chain.packages() {
            items.push(json!({
                "name": pkg.name,
                "version": pkg.version,
                "layer": "package",
            }));
        }
    }
    let local_scripts = state.workspace_dir.join("scripts");
    if let Ok(rd) = std::fs::read_dir(&local_scripts) {
        for entry in rd.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if !name.starts_with('.') {
                    items.push(json!({
                        "name": name,
                        "version": "local",
                        "layer": "workspace",
                    }));
                }
            }
        }
    }
    Json(json!({ "scripts": items })).into_response()
}

async fn get_registry_packs(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    match crate::registry::scan_store(&state.store_dir) {
        Ok(entries) => Json(entries).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}
