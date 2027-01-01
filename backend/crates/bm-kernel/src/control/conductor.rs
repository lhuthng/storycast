//! Persistent per-workspace Conductor HTTP/JSON + SSE control server.

mod audition;
mod cast;
mod manual;
mod providers;
mod retake;
mod run;
mod stages;
mod stats;
mod workers;
mod workspace;

pub(super) use workers::apply_policy_patch;

use super::fleet_bridge::FleetBridge;
use super::{bearer_token, media, sse_event, LogQuery, SseStream};
use anyhow::{Context, Result};
use axum::extract::{FromRequestParts, Path as AxumPath, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use bm_protocol::{
    ControlEvent, HealthResponse, ConductorLock, LogLevel, LogRecord, LogSource, WorkerSummary,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::cast_studio::CharacterIndex;
use crate::logbus::LogBus;
use crate::paths::StorePaths;
use crate::protocol::{self, INTERFACE};
use crate::workspace::Workspace;

#[derive(Clone)]
struct InFlightJob {
    worker: String,
    unit: crate::ids::Unit,
    step: crate::steps::StepId,
    label: String,
    chapter_ordinal: Option<usize>,
}

struct CachedWorkspace {
    ledger_len: u64,
    ledger_mtime: Option<std::time::SystemTime>,
    settings_len: u64,
    settings_mtime: Option<std::time::SystemTime>,
    ws: Arc<Workspace>,
}

#[derive(Clone)]
struct ConductorState {
    workspace_dir: PathBuf,
    store_dir: PathBuf,
    workspace_name: String,
    conductor_id: String,
    auth_token: String,
    join_secret: String,
    log_bus: LogBus,
    run_state: Arc<RwLock<String>>,
    run_active: Arc<AtomicBool>,
    run_pause: Arc<AtomicBool>,
    run_stop: Arc<AtomicBool>,
    run_retry: Arc<Mutex<Option<Sender<crate::fleet::RetryRequest>>>>,
    workers: Arc<RwLock<BTreeMap<String, WorkerSummary>>>,
    in_flight: Arc<RwLock<Vec<InFlightJob>>>,
    local_worker_pid: Arc<RwLock<Option<u32>>>,
    provisioning: Arc<RwLock<BTreeSet<String>>>,
    character_index: Arc<RwLock<Option<CharacterIndex>>>,
    audition: audition::AuditionCache,
    model_health: Arc<RwLock<crate::health::ModelHealth>>,
    provider_models: Arc<RwLock<BTreeMap<String, providers::CachedModels>>>,
    stats_cache: Arc<RwLock<BTreeMap<String, stats::StatsCache>>>,
    workspace_cache: Arc<Mutex<Option<CachedWorkspace>>>,
    ws_lock: Arc<Mutex<()>>,
    llm_doc_lock: Arc<Mutex<()>>,
    events: broadcast::Sender<ControlEvent>,
    fleet: Arc<FleetBridge>,
    shutdown_notify: Arc<tokio::sync::Notify>,
}

impl ConductorState {
    pub(super) fn workspace_snapshot(&self) -> Result<Arc<Workspace>> {
        let (ledger_len, ledger_mtime) = file_sig(&self.workspace_dir.join("ledger.jsonl"));
        let (settings_len, settings_mtime) = file_sig(&self.workspace_dir.join("settings.json"));
        let mut guard = self
            .workspace_cache
            .lock()
            .map_err(|_| anyhow::anyhow!("workspace cache lock is poisoned"))?;
        if let Some(cached) = guard.as_ref() {
            if cached.ledger_len == ledger_len
                && cached.ledger_mtime == ledger_mtime
                && cached.settings_len == settings_len
                && cached.settings_mtime == settings_mtime
            {
                return Ok(Arc::clone(&cached.ws));
            }
        }
        let ws = Arc::new(Workspace::open_dir(&self.workspace_dir)?);
        *guard = Some(CachedWorkspace {
            ledger_len,
            ledger_mtime,
            settings_len,
            settings_mtime,
            ws: Arc::clone(&ws),
        });
        Ok(ws)
    }

    pub(super) fn invalidate_workspace_cache(&self) {
        if let Ok(mut guard) = self.workspace_cache.lock() {
            *guard = None;
        }
    }
}

fn file_sig(path: &std::path::Path) -> (u64, Option<std::time::SystemTime>) {
    match std::fs::metadata(path) {
        Ok(meta) => (meta.len(), meta.modified().ok()),
        Err(_) => (0, None),
    }
}

/// Extractor enforcing the Conductor bearer token before handler entry.
struct Authed;

impl FromRequestParts<ConductorState> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ConductorState,
    ) -> std::result::Result<Self, Self::Rejection> {
        let token = bearer_token(&parts.headers)
            .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
        if !protocol::secret_matches(token, &state.auth_token) {
            return Err(ApiError::unauthorized("invalid bearer token"));
        }
        Ok(Self)
    }
}

/// Structured HTTP error returned by Conductor control handlers.
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn unauthorized(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: msg.into(),
        }
    }

    fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
        }
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
        }
    }

    fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
        }
    }

    fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        Self::internal(format!("{err:#}"))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}

type ApiResult<T> = std::result::Result<T, ApiError>;

/// Builder/entry point for the persistent per-workspace Conductor HTTP+SSE server.
pub struct ConductorServer {
    workspace_dir: PathBuf,
    _store_paths: StorePaths,
    join_secret: String,
    log_bus: LogBus,
}

/// Running handle for an `ConductorServer`. Removes `.conductor.lock` on shutdown.
pub struct ConductorHandle {
    addr: SocketAddr,
    auth_token: String,
    conductor_id: String,
    workspace_dir: PathBuf,
    state: ConductorState,
    shutdown: Option<oneshot::Sender<()>>,
}

impl ConductorHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    pub fn conductor_id(&self) -> &str {
        &self.conductor_id
    }

    pub fn log_bus(&self) -> &LogBus {
        &self.state.log_bus
    }

    /// Resolves when `POST /shutdown` asks this Conductor process to exit cleanly.
    pub async fn wait_for_shutdown(&self) {
        self.state.shutdown_notify.notified().await;
    }

    /// Registers or updates a worker in the Conductor's live roster and broadcasts
    /// an SSE `WorkerUpdated` event.
    pub fn upsert_worker(&self, summary: WorkerSummary) {
        if let Ok(mut map) = self.state.workers.write() {
            map.insert(summary.worker_id.clone(), summary.clone());
        }
        let _ = self.state.events.send(ControlEvent::WorkerUpdated(summary));
    }

    /// Emits a structured log record into both `LogBus` and the SSE stream.
    pub fn emit_log(&self, mut record: LogRecord) -> LogRecord {
        if record.conductor_id.is_none() {
            record.conductor_id = Some(self.conductor_id.clone());
        }
        let emitted = self.state.log_bus.emit(record);
        let _ = self.state.events.send(ControlEvent::Log(emitted.clone()));
        emitted
    }

    /// Gracefully stops the HTTP listener, fleet TLS bridge, and removes `.conductor.lock`.
    pub fn shutdown(mut self) {
        self.state.fleet.shutdown();
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        ConductorLock::remove(&self.workspace_dir);
    }
}

impl Drop for ConductorHandle {
    fn drop(&mut self) {
        self.state.fleet.shutdown();
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        ConductorLock::remove(&self.workspace_dir);
    }
}

impl ConductorServer {
    pub fn new(workspace_dir: PathBuf, store_paths: StorePaths, join_secret: String) -> Result<Self> {
        let log_bus = LogBus::open(workspace_dir.join("logs").join("conductor.jsonl"))?;
        Ok(Self {
            workspace_dir,
            _store_paths: store_paths,
            join_secret,
            log_bus,
        })
    }

    /// Binds to `bind_addr` (e.g. `"127.0.0.1:0"`), writes `.conductor.lock`, and
    /// spawns the `axum` server on the current Tokio runtime.
    pub async fn bind(self, bind_addr: &str) -> Result<ConductorHandle> {
        // Single-instance guard: 1 workspace = 1 live Conductor.
        if let Ok(existing) = ConductorLock::read(&self.workspace_dir) {
            if existing.pid != std::process::id() && is_pid_alive(existing.pid) {
                anyhow::bail!(
                    "conductor already running for this workspace (pid {}, port {})",
                    existing.pid,
                    existing.port
                );
            }
            ConductorLock::remove(&self.workspace_dir);
        }
        let ws = Workspace::open_dir(&self.workspace_dir)?;
        let workspace_name = ws.name().to_owned();
        let auth_token = protocol::new_secret();
        let conductor_id = format!("cond_{}", &protocol::new_secret()[..12]);
        let (events, _) = broadcast::channel(1024);
        let workers = Arc::new(RwLock::new(BTreeMap::new()));
        let fleet = FleetBridge::start(
            conductor_id.clone(),
            self.join_secret.clone(),
            Arc::clone(&workers),
            events.clone(),
            self.log_bus.clone(),
        )?;

        let state = ConductorState {
            workspace_dir: self.workspace_dir.clone(),
            store_dir: self._store_paths.store_dir.clone(),
            workspace_name: workspace_name.clone(),
            conductor_id: conductor_id.clone(),
            auth_token: auth_token.clone(),
            join_secret: self.join_secret,
            log_bus: self.log_bus,
            run_state: Arc::new(RwLock::new("idle".to_owned())),
            run_active: Arc::new(AtomicBool::new(false)),
            run_pause: Arc::new(AtomicBool::new(false)),
            run_stop: Arc::new(AtomicBool::new(false)),
            run_retry: Arc::new(Mutex::new(None)),
            workers,
            in_flight: Arc::new(RwLock::new(Vec::new())),
            local_worker_pid: Arc::new(RwLock::new(None)),
            provisioning: Arc::new(RwLock::new(BTreeSet::new())),
            character_index: Arc::new(RwLock::new(None)),
            audition: Default::default(),
            model_health: Arc::new(RwLock::new(Default::default())),
            provider_models: Arc::new(RwLock::new(BTreeMap::new())),
            stats_cache: Arc::new(RwLock::new(BTreeMap::new())),
            workspace_cache: Arc::new(Mutex::new(None)),
            ws_lock: Arc::new(Mutex::new(())),
            llm_doc_lock: Arc::new(Mutex::new(())),
            events,
            fleet,
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
        };

        let listener = TcpListener::bind(bind_addr)
            .await
            .with_context(|| format!("binding conductor control server on {bind_addr}"))?;
        let addr = listener.local_addr()?;

        let lock = ConductorLock {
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
            .route("/workspace", get(workspace::get_workspace))
            .route(
                "/settings",
                get(workspace::get_settings).patch(workspace::patch_settings),
            )
            .route("/chapters", get(workspace::get_chapters))
            .route(
                "/chapters/{id}/composition",
                get(workspace::get_chapter_composition),
            )
            .route("/chapters/{id}/stages", get(stages::get_chapter_stages))
            .route(
                "/chapters/{id}/steps/{step}/manual-prompt",
                get(manual::get_manual_prompt),
            )
            .route(
                "/chapters/{id}/steps/{step}/manual-submit",
                post(manual::post_manual_submit),
            )
            .route(
                "/chapters/{id}/takes/{line_id}/retake",
                post(retake::retake_take),
            )
            .route("/chapters/retry", post(workspace::retry_failed))
            .route("/chapters/{id}/retry", post(workspace::retry_chapter))
            .route("/voices", get(workspace::get_voices))
            .route("/audition", post(audition::audition))
            .route("/providers", get(providers::list_providers))
            .route(
                "/providers/{id}",
                put(providers::put_provider).delete(providers::delete_provider),
            )
            .route("/providers/{id}/test", post(providers::test_provider))
            .route("/providers/{id}/models", get(providers::provider_models))
            .route("/provider-models/search", post(providers::search_provider_models_draft))
            .route(
                "/providers/{id}/health/clear",
                post(providers::clear_provider_health),
            )
            .route("/stats", get(stats::get_stats))
            .route("/scripts", get(workspace::get_scripts))
            .route("/characters", get(cast::get_characters))
            .route(
                "/characters/{id}/segments",
                get(cast::get_character_segments),
            )
            .route("/characters/{id}/voice", post(cast::replace_character_voice))
            .route("/characters/merge", post(cast::merge_characters))
            .route("/registry/packs", get(workspace::get_registry_packs))
            .route("/preflight", get(workspace::get_preflight))
            .route("/packs/install", post(workspace::install_pack))
            .route("/import", post(workspace::import_local))
            .route("/join", get(workers::get_join_info))
            .route("/workers", get(workers::get_workers))
            .route(
                "/workers/configured",
                get(workers::get_configured_workers).post(workers::save_configured_worker),
            )
            .route(
                "/workers/configured/{alias}",
                delete(workers::delete_configured_worker),
            )
            .route("/workers/local", post(workers::spawn_local_worker))
            .route("/workers/probe", post(workers::probe_worker_host))
            .route("/workers/provision", post(workers::provision_ssh_worker))
            .route("/workers/{id}/token", post(workers::mint_worker_token))
            .route("/workers/{id}/policy", post(workers::update_worker_policy))
            .route("/workers/{id}/recheck", post(workers::recheck_worker_relay))
            .route(
                "/workers/{id}/install-engine",
                post(workers::install_engine_relay),
            )
            .route("/workers/{id}/drain", post(workers::drain_worker_relay))
            .route("/workers/{id}/connect", post(workers::connect_worker_relay))
            .route(
                "/workers/{id}/disconnect",
                post(workers::disconnect_worker_relay),
            )
            .route(
                "/workers/{id}/shutdown",
                post(workers::shutdown_worker_relay),
            )
            .route("/logs", get(get_logs))
            .route("/events", get(events_sse))
            .route("/media/blob/{kind}/{hash}", get(get_media_blob))
            .route("/pause", post(run::pause_run))
            .route("/resume", post(run::resume_run))
            .route("/run/resume", post(run::resume_run))
            .route("/stop", post(run::stop_run))
            .route("/shutdown", post(run::shutdown_conductor))
            .with_state(state.clone());

        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });

        Ok(ConductorHandle {
            addr,
            auth_token,
            conductor_id,
            workspace_dir: self.workspace_dir,
            state,
            shutdown: Some(tx),
        })
    }
}

async fn health(State(state): State<ConductorState>) -> Json<HealthResponse> {
    let run_state = state
        .run_state
        .read()
        .map(|s| s.clone())
        .unwrap_or_else(|_| "unknown".to_owned());
    Json(HealthResponse {
        ok: true,
        role: "conductor".to_owned(),
        version: crate::build_info::VERSION.to_owned(),
        git_sha: crate::build_info::GIT_SHA.to_owned(),
        interface: INTERFACE,
        workspace: Some(state.workspace_name.clone()),
        state: run_state,
    })
}

async fn get_logs(
    _auth: Authed,
    State(state): State<ConductorState>,
    Query(query): Query<LogQuery>,
) -> Json<Vec<LogRecord>> {
    let filter = query.into_filter(None);
    Json(state.log_bus.query(&filter))
}

async fn events_sse(_auth: Authed, State(state): State<ConductorState>) -> Response {
    let mut rx = state.events.subscribe();
    let (tx, out_rx) = mpsc::channel(256);
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Some(sse) = sse_event(&ev) {
                        match tx.try_send(Ok(sse)) {
                            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                            Err(mpsc::error::TrySendError::Closed(_)) => break,
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    Sse::new(SseStream(out_rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn get_media_blob(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath((kind, hash)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let store_path = state.workspace_dir.join("store");
    tokio::task::spawn_blocking(move || {
        let store = crate::store::Store::open(&store_path);
        media::serve_blob_range(&store, &kind, &hash, &headers)
    })
    .await
    .map_err(|e| ApiError::internal(format!("media task failed: {e}")))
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

fn emit_job_log(
    state: &ConductorState,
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
        source: LogSource::Conductor,
        worker_id: None,
        worker_alias,
        conductor_id: Some(state.conductor_id.clone()),
        chapter,
        step,
        unit: None,
        kind: kind.to_owned(),
        message,
        meta: Value::Null,
    });
    let _ = state.events.send(ControlEvent::Log(rec));
}

fn emit_conductor_log(state: &ConductorState, level: LogLevel, kind: &str, message: String) {
    emit_job_log(state, level, kind, None, None, None, message);
}

/// Capabilities advertised by every currently connected worker, flattened.
fn connected_capabilities(state: &ConductorState) -> Vec<String> {
    let mut caps: Vec<String> = Vec::new();
    if let Ok(workers) = state.workers.read() {
        for worker in workers.values().filter(|w| w.online) {
            for cap in &worker.capabilities {
                if !caps.contains(cap) {
                    caps.push(cap.clone());
                }
            }
        }
    }
    caps
}

fn resolved_registry_url(state: &ConductorState) -> String {
    bm_protocol::resolve_config(Some(&state.store_dir))
        .map(|cfg| cfg.registry_url)
        .unwrap_or_default()
}

/// Blocking preflight check for the conductor's workspace; call off the async runtime.
fn run_preflight(state: &ConductorState) -> Result<bm_protocol::PreflightReport> {
    let ws = state.workspace_snapshot()?;
    let registry_url = resolved_registry_url(state);
    let capabilities = connected_capabilities(state);
    Ok(crate::preflight::check_workspace(
        &ws,
        &state.store_dir,
        &registry_url,
        &capabilities,
    ))
}
