//! Persistent per-workspace Inductor HTTP/JSON + SSE control server.

use super::{bearer_token, media, sse_event, LogQuery, SseStream};
use anyhow::{Context, Result};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bm_protocol::{
    ControlEvent, GrantScope, HealthResponse, InductorLock, LogLevel, LogRecord, LogSource,
    WorkerGrantClaims, WorkerGrantResponse, WorkerPolicyPatch, WorkerSummary,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::cast_studio::{self, CharacterIndex};
use crate::grant;
use crate::logbus::LogBus;
use crate::paths::StorePaths;
use crate::protocol::{self, INTERFACE};
use crate::settings::Settings;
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
    workers: Arc<RwLock<BTreeMap<String, WorkerSummary>>>,
    events: broadcast::Sender<ControlEvent>,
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

    /// Gracefully stops the HTTP listener and removes `.inductor.lock`.
    pub fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        InductorLock::remove(&self.workspace_dir);
    }
}

impl Drop for InductorHandle {
    fn drop(&mut self) {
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
        let ws = Workspace::open_dir(&self.workspace_dir)?;
        let workspace_name = ws.name().to_owned();
        let auth_token = protocol::new_secret();
        let inductor_id = format!("ind_{}", &protocol::new_secret()[..12]);
        let (events, _) = broadcast::channel(1024);

        let state = InductorState {
            workspace_dir: self.workspace_dir.clone(),
            store_dir: self._store_paths.store_dir.clone(),
            workspace_name: workspace_name.clone(),
            inductor_id: inductor_id.clone(),
            auth_token: auth_token.clone(),
            join_secret: self.join_secret,
            log_bus: self.log_bus,
            run_state: Arc::new(RwLock::new("idle".to_owned())),
            workers: Arc::new(RwLock::new(BTreeMap::new())),
            events,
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
            .route("/characters", get(get_characters))
            .route("/characters/{id}/segments", get(get_character_segments))
            .route("/characters/{id}/voice", post(replace_character_voice))
            .route("/characters/merge", post(merge_characters))
            .route("/registry/packs", get(get_registry_packs))
            .route("/workers", get(get_workers))
            .route("/workers/local", post(register_local_worker))
            .route("/workers/{id}/token", post(mint_worker_token))
            .route("/workers/{id}/policy", post(update_worker_policy))
            .route("/logs", get(get_logs))
            .route("/events", get(events_sse))
            .route("/media/blob/{kind}/{hash}", get(get_media_blob))
            .route("/pause", post(pause_run))
            .route("/resume", post(resume_run))
            .route("/stop", post(stop_run))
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
    let chapters: Vec<Value> = book
        .chapters()
        .into_iter()
        .enumerate()
        .map(|(idx, id)| {
            let title = book
                .find(crate::book::NodeId::Chapter { id })
                .map(|n| n.title.as_str())
                .unwrap_or("");
            json!({
                "id": id.to_string(),
                "ordinal": idx + 1,
                "title": title,
            })
        })
        .collect();
    Json(json!({ "chapters": chapters })).into_response()
}

async fn register_local_worker(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let origins = state.store_dir.join("origins");
    let capabilities = if origins.is_dir() {
        crate::capability::detect(&origins, &[])
    } else {
        crate::capability::probe_tools()
    };
    let worker_id = crate::auto_off::load_or_create_worker_id(&state.store_dir)
        .unwrap_or_else(|_| format!("w_{}", &protocol::new_secret()[..12]));
    let summary = WorkerSummary {
        worker_id: worker_id.clone(),
        alias: "local".to_owned(),
        online: true,
        draining: false,
        capabilities,
        priority_chain: bm_protocol::PriorityChain::default(),
        max_jobs: None,
        active_jobs: 0,
        auto_off: bm_protocol::AutoOffPolicy::default(),
        inspect_url: None,
        version: crate::build_info::VERSION.to_owned(),
    };
    if let Ok(mut map) = state.workers.write() {
        map.insert(worker_id.clone(), summary.clone());
    }
    let _ = state.events.send(ControlEvent::WorkerUpdated(summary.clone()));
    let emitted = state.log_bus.emit(LogRecord {
        seq: 0,
        ts: String::new(),
        level: LogLevel::Info,
        source: LogSource::Inductor,
        worker_id: Some(worker_id),
        worker_alias: Some("local".to_owned()),
        inductor_id: Some(state.inductor_id.clone()),
        chapter: None,
        step: None,
        unit: None,
        kind: "worker.join".to_owned(),
        message: format!("@local joined ({} capabilities)", summary.capabilities.len()),
        meta: Value::Null,
    });
    let _ = state.events.send(ControlEvent::Log(emitted));
    Json(summary).into_response()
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
    set_run_state(&state, &headers, "paused")
}

async fn resume_run(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    set_run_state(&state, &headers, "running")
}

async fn stop_run(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    set_run_state(&state, &headers, "stopping")
}

fn set_run_state(state: &InductorState, headers: &HeaderMap, next: &str) -> Response {
    if let Err(resp) = require_auth(state, headers) {
        return resp;
    }
    if let Ok(mut cur) = state.run_state.write() {
        *cur = next.to_owned();
    }
    let _ = state.events.send(ControlEvent::RunState {
        state: next.to_owned(),
    });
    let _ = state.log_bus.emit(LogRecord {
        seq: 0,
        ts: String::new(),
        level: LogLevel::Info,
        source: LogSource::Inductor,
        worker_id: None,
        worker_alias: None,
        inductor_id: Some(state.inductor_id.clone()),
        chapter: None,
        step: None,
        unit: None,
        kind: "run.state".to_owned(),
        message: format!("inductor state -> {next}"),
        meta: Value::Null,
    });
    Json(json!({ "state": next })).into_response()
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

async fn get_characters(State(state): State<InductorState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_auth(&state, &headers) {
        return resp;
    }
    let ws = match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => ws,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    match CharacterIndex::build(&ws) {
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
    let ws = match Workspace::open_dir(&state.workspace_dir) {
        Ok(ws) => ws,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    };
    match CharacterIndex::build(&ws) {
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
        Ok(impact) => Json(impact).into_response(),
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
        Ok(impact) => Json(impact).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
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
