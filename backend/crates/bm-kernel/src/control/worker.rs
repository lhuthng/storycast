//! Direct Worker HTTP/JSON + SSE inspection and control server, authorized
//! by Conductor-minted Worker Grants and strictly scoped per `conductor_id`.

use super::conductor::apply_policy_patch;
use super::{bearer_token, sse_event, LogQuery, SseStream};
use anyhow::{Context, Result};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bm_protocol::{
    ControlEvent, GrantScope, HealthResponse, LogRecord, WorkerGrantClaims, WorkerPolicyPatch,
    WorkerSummary,
};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::grant;
use crate::logbus::LogBus;
use crate::protocol::INTERFACE;

#[derive(Clone)]
struct WorkerState {
    secret: String,
    origins: Option<PathBuf>,
    log_bus: LogBus,
    summary: Arc<RwLock<WorkerSummary>>,
    events: broadcast::Sender<(Option<String>, ControlEvent)>,
}

/// Direct HTTP/JSON + SSE server for a Worker node.
pub struct WorkerServer {
    secret: String,
    origins: Option<PathBuf>,
    log_bus: LogBus,
    summary: WorkerSummary,
}

/// Running handle for a `WorkerServer`.
pub struct WorkerServerHandle {
    addr: SocketAddr,
    state: WorkerState,
    shutdown: Option<oneshot::Sender<()>>,
}

impl WorkerServerHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn log_bus(&self) -> &LogBus {
        &self.state.log_bus
    }

    /// Emits a log record tagged with `record.conductor_id` and pushes it only to
    /// SSE subscribers authorized for that same conductor.
    pub fn emit_log(&self, record: LogRecord) -> LogRecord {
        let conductor_id = record.conductor_id.clone();
        let emitted = self.state.log_bus.emit(record);
        let _ = self
            .state
            .events
            .send((conductor_id, ControlEvent::Log(emitted.clone())));
        emitted
    }

    pub fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for WorkerServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

impl WorkerServer {
    pub fn new(
        secret: String,
        origins: Option<PathBuf>,
        log_bus: LogBus,
        summary: WorkerSummary,
    ) -> Self {
        Self {
            secret,
            origins,
            log_bus,
            summary,
        }
    }

    /// Binds to `bind_addr` (e.g. `"127.0.0.1:0"`) and starts serving.
    pub async fn bind(mut self, bind_addr: &str) -> Result<WorkerServerHandle> {
        let listener = TcpListener::bind(bind_addr)
            .await
            .with_context(|| format!("binding worker control server on {bind_addr}"))?;
        let addr = listener.local_addr()?;
        self.summary.inspect_url = Some(format!("http://{addr}"));
        let (events, _) = broadcast::channel(1024);
        let state = WorkerState {
            secret: self.secret,
            origins: self.origins,
            log_bus: self.log_bus,
            summary: Arc::new(RwLock::new(self.summary)),
            events,
        };

        let router = Router::new()
            .route("/health", get(health))
            .route("/status", get(status))
            .route("/logs", get(logs))
            .route("/events", get(events_sse))
            .route("/policy", post(update_policy))
            .route("/recheck", post(recheck_capabilities))
            .route("/drain", post(toggle_drain))
            .with_state(state.clone());

        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });

        Ok(WorkerServerHandle {
            addr,
            state,
            shutdown: Some(tx),
        })
    }
}

#[allow(clippy::result_large_err)]
fn require_grant(
    state: &WorkerState,
    headers: &HeaderMap,
    required: GrantScope,
) -> Result<WorkerGrantClaims, Response> {
    let Some(token) = bearer_token(headers) else {
        return Err((StatusCode::UNAUTHORIZED, "missing worker grant token").into_response());
    };
    let claims = grant::verify_grant(&state.secret, token, grant::now_unix(), required)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("{e:#}")).into_response())?;
    let expected_worker = state
        .summary
        .read()
        .map(|s| s.worker_id.clone())
        .unwrap_or_default();
    if !expected_worker.is_empty() && claims.worker_id != expected_worker {
        return Err((StatusCode::FORBIDDEN, "worker grant targets another worker").into_response());
    }
    Ok(claims)
}

async fn health(State(state): State<WorkerState>) -> Json<HealthResponse> {
    let draining = state
        .summary
        .read()
        .map(|s| s.draining)
        .unwrap_or(false);
    Json(HealthResponse {
        ok: true,
        role: "worker".to_owned(),
        version: crate::build_info::VERSION.to_owned(),
        git_sha: crate::build_info::GIT_SHA.to_owned(),
        interface: INTERFACE,
        workspace: None,
        state: if draining { "draining" } else { "online" }.to_owned(),
    })
}

async fn status(State(state): State<WorkerState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_grant(&state, &headers, GrantScope::Read) {
        return resp;
    }
    match state.summary.read() {
        Ok(summary) => Json(summary.clone()).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn logs(
    State(state): State<WorkerState>,
    headers: HeaderMap,
    Query(query): Query<LogQuery>,
) -> Response {
    let claims = match require_grant(&state, &headers, GrantScope::Read) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    // Strictly isolate worker logs to the conductor that minted this grant.
    let filter = query.into_filter(Some(claims.conductor_id));
    Json(state.log_bus.query(&filter)).into_response()
}

async fn events_sse(State(state): State<WorkerState>, headers: HeaderMap) -> Response {
    let claims = match require_grant(&state, &headers, GrantScope::Read) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let scope_conductor = claims.conductor_id;
    let mut rx = state.events.subscribe();
    let (tx, out_rx) = mpsc::channel(256);
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok((conductor_id, ev)) => {
                    if conductor_id.as_deref() != Some(scope_conductor.as_str()) {
                        continue;
                    }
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

async fn update_policy(
    State(state): State<WorkerState>,
    headers: HeaderMap,
    Json(patch): Json<WorkerPolicyPatch>,
) -> Response {
    let claims = match require_grant(&state, &headers, GrantScope::Admin) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let updated = {
        let Ok(mut summary) = state.summary.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        apply_policy_patch(&mut summary, &patch);
        summary.clone()
    };
    let _ = state.events.send((
        Some(claims.conductor_id),
        ControlEvent::WorkerUpdated(updated.clone()),
    ));
    Json(updated).into_response()
}

async fn recheck_capabilities(State(state): State<WorkerState>, headers: HeaderMap) -> Response {
    let claims = match require_grant(&state, &headers, GrantScope::Admin) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let probed = match state.origins.as_deref() {
        Some(origins) => crate::capability::detect(origins, &[]),
        None => crate::capability::probe_tools(),
    };
    let updated = {
        let Ok(mut summary) = state.summary.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        summary.capabilities = probed;
        summary.clone()
    };
    let _ = state.events.send((
        Some(claims.conductor_id),
        ControlEvent::WorkerUpdated(updated.clone()),
    ));
    Json(updated).into_response()
}

async fn toggle_drain(State(state): State<WorkerState>, headers: HeaderMap) -> Response {
    let claims = match require_grant(&state, &headers, GrantScope::Admin) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let updated = {
        let Ok(mut summary) = state.summary.write() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        summary.draining = !summary.draining;
        summary.clone()
    };
    let _ = state.events.send((
        Some(claims.conductor_id),
        ControlEvent::WorkerUpdated(updated.clone()),
    ));
    Json(updated).into_response()
}
