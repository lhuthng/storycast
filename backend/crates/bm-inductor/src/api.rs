//! Control API: the only way workers and operators talk to the scheduler.

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Json},
    routing::{delete, get, post},
    Router,
};
use bm_proto::{
    Complete, Heartbeat, Machine, MachineState, ModelStatus, OpRequest, OpResult, Register, Roster,
    Task, TaskRequest, VoiceInfo,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use crate::state::Inner;

/// The TTS sidecar the inductor talks to. LAN-only and unauthenticated, same
const SIDECAR: &str = "http://127.0.0.1:8818";

pub type Shared = Arc<tokio::sync::Mutex<Inner>>;

#[derive(Deserialize)]
struct TaskQuery {
    worker_id: String,
}

async fn register(State(st): State<Shared>, Json(r): Json<Register>) -> impl IntoResponse {
    let mut inner = st.lock().await;
    // A registration is a liveness report with nothing to report yet. It goes
    let beat = Heartbeat {
        worker_id: r.worker_id,
        addr: r.addr,
        task_id: None,
        stage: None,
        chapter: None,
        progress: 0.0,
        activity: String::new(),
        eta_secs: None,
        ts: bm_proto::now_secs(),
        hostname: r.hostname,
        alias: String::new(),
        cpu_pct: None,
        mem_pct: None,
        mem_gb: None,
        // A registration has not measured the box yet; the next beat does.
        sidecars: None,
        sidecar_gb: None,
        capabilities: r.capabilities,
        sources_stages: r.sources_stages,
        // A registration has not read the voice store yet; the next beat does.
        voices_hash: None,
        // A registration carries no sidecar belief; the next beat does.
        sidecar_keep: None,
        tts_threads: None,
        cores: None,
        model: None,
    };
    inner.observe(&beat);
    inner.save();
    Json(serde_json::json!({"ok": true}))
}

async fn heartbeat(State(st): State<Shared>, Json(h): Json<Heartbeat>) -> impl IntoResponse {
    let mut inner = st.lock().await;
    // Whether the report arrived by post or by the dispatcher's poll, it lands
    inner.observe(&h);
    let wants_grant = h
        .model
        .as_ref()
        .is_some_and(|m| m.state == bm_proto::ModelState::NeedsGrant);
    let model_grant = if wants_grant {
        inner.model_grant_for(&h.worker_id)
    } else {
        None
    };
    inner.save();
    Json(
        serde_json::to_value(&bm_proto::HeartbeatAck {
            ok: true,
            shutdown: inner.shutdown_requested,
            model_grant,
        })
        .unwrap_or(serde_json::json!({"ok": true})),
    )
}

#[derive(Deserialize)]
struct ModelGrantReq {
    worker_id: String,
    #[serde(default)]
    engine: String,
}

/// Explicit operator grant for one worker's gated model download.
async fn model_grant(State(st): State<Shared>, Json(r): Json<ModelGrantReq>) -> impl IntoResponse {
    let mut inner = st.lock().await;
    match inner.issue_model_grant(&r.worker_id, &r.engine) {
        Ok(grant) => Json(serde_json::json!({
            "ok": true,
            "grant": grant,
            "message": format!("model grant issued for {}", grant.engine),
        })),
        Err(e) => Json(serde_json::json!({
            "ok": false,
            "grant": null,
            "message": e,
        })),
    }
}

/// Proxy one declared model file to a worker holding a live grant. The host
/// adds its Hugging Face token here; it never travels to the worker.
async fn model_file(
    State(st): State<Shared>,
    Path((id, file)): Path<(String, String)>,
) -> axum::response::Response {
    let engine = {
        let inner = st.lock().await;
        inner.model_file_target(&id, &file)
    };
    let engine = match engine {
        Ok(e) => e,
        Err(e) => return (StatusCode::NOT_FOUND, e).into_response(),
    };
    let Some(source) = bm_core::voices::hf_source(&engine) else {
        return (StatusCode::NOT_FOUND, format!("{engine} has no HF source")).into_response();
    };
    let Some(decl) = source.files.iter().find(|f| f.name == file) else {
        return (StatusCode::NOT_FOUND, "file is not declared".to_string()).into_response();
    };
    let Some(token) = bm_core::model::hf_token() else {
        return (
            StatusCode::UNAUTHORIZED,
            "host has no Hugging Face token".to_string(),
        )
            .into_response();
    };
    let http = match reqwest::Client::builder()
        .timeout(Duration::from_secs(1800))
        .build()
    {
        Ok(c) => c,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let url = bm_core::model::hf_url(source, decl);
    let resp = match http.get(&url).bearer_auth(&token).send().await {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("Hugging Face unreachable: {e}"),
            )
                .into_response()
        }
    };
    if matches!(resp.status().as_u16(), 401 | 403) {
        return (
            StatusCode::UNAUTHORIZED,
            "Hugging Face refused the host token".to_string(),
        )
            .into_response();
    }
    if !resp.status().is_success() {
        return (
            StatusCode::BAD_GATEWAY,
            format!("Hugging Face answered HTTP {}", resp.status().as_u16()),
        )
            .into_response();
    }
    let mut builder = axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream");
    if let Some(len) = resp.content_length() {
        builder = builder.header(header::CONTENT_LENGTH, len.to_string());
    }
    match builder.body(axum::body::Body::from_stream(resp.bytes_stream())) {
        Ok(r) => r.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn task(State(st): State<Shared>, Query(q): Query<TaskQuery>) -> impl IntoResponse {
    let mut inner = st.lock().await;
    match inner.offer(&q.worker_id) {
        Some(offer) => (StatusCode::OK, Json(serde_json::to_value(offer).unwrap())).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn complete(State(st): State<Shared>, Json(c): Json<Complete>) -> impl IntoResponse {
    // Shipments first: a Done row's file must already be home when the
    if !c.unit_files.is_empty() {
        let (layout, engine) = {
            let inner = st.lock().await;
            (inner.layout.clone(), inner.settings.engine.clone())
        };
        store_shipments(&layout, &engine, &c.task_id, &c.unit_files);
    }
    let (line, pending) = {
        let mut inner = st.lock().await;
        let line = inner.complete(&c);
        (line, inner.take_upload_pending())
    };
    println!("{line}");
    for chapter in pending {
        spawn_chapter_upload(st.clone(), chapter);
    }
    Json(serde_json::json!({"ok": true}))
}

/// Push one chapter whose merge just landed, when the workspace auto-uploads.
/// Detached: the completion handler answers the worker now, not after an upload.
pub(crate) fn spawn_chapter_upload(st: Shared, chapter: u32) {
    tokio::spawn(async move {
        let (layout, upload) = {
            let inner = st.lock().await;
            (inner.layout.clone(), inner.settings.upload.clone())
        };
        if upload.url.trim().is_empty() {
            return;
        }
        // No file and a confirmed delivery is the healthy steady state of the
        // output-off mode: nothing to send, and certainly nothing to rebuild.
        match bm_core::upload::chapter(&layout, chapter) {
            Ok(Some(_)) => {}
            Ok(None) => {
                let mut inner = st.lock().await;
                if inner.delivered.contains_key(&chapter) {
                    inner.push_event(
                        "info",
                        format!("upload ch{chapter}: already delivered, nothing on disk to send"),
                    );
                } else {
                    inner.push_event(
                        "error",
                        format!(
                            "upload ch{chapter}: no finished mp3 in {} — the chapter needs a merge first",
                            layout.output().display()
                        ),
                    );
                }
                return;
            }
            Err(e) => {
                st.lock()
                    .await
                    .push_event("error", format!("upload ch{chapter}: {e:#}"));
                return;
            }
        }
        let http = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(1800))
            .build()
        {
            Ok(http) => http,
            Err(e) => {
                st.lock()
                    .await
                    .push_event("error", format!("upload ch{chapter}: no client: {e}"));
                return;
            }
        };
        let pushed = match bm_core::upload::push_chapter(&upload, &http, &layout, chapter).await {
            Ok(pushed) => pushed,
            Err(e) => {
                st.lock()
                    .await
                    .push_event("error", format!("upload ch{chapter} failed: {e:#}"));
                return;
            }
        };
        let sent = pushed.report.created + pushed.report.replaced;
        let mut inner = st.lock().await;
        inner.delivered.insert(
            chapter,
            crate::state::Delivery {
                sha256: pushed.sha256,
                at: bm_proto::now_secs(),
            },
        );
        let text = if sent == 0 {
            format!("upload ch{chapter}: already on the server")
        } else {
            format!(
                "upload ch{chapter}: {} created, {} replaced ({:.1} MB)",
                pushed.report.created,
                pushed.report.replaced,
                pushed.report.bytes as f64 / (1024.0 * 1024.0)
            )
        };
        inner.push_event(if sent == 0 { "info" } else { "ok" }, text);
        if !inner.settings.retain.output {
            inner.layout.drop_chapter_outputs(chapter, &[]);
        }
        inner.save();
    });
}

/// Store the takes a completion report ships, before the row turns Done.
pub(crate) fn store_shipments(
    layout: &bm_core::Layout,
    engine: &str,
    task_id: &str,
    files: &[bm_proto::UnitFile],
) {
    let Some(chapter) = task_id
        .split(':')
        .nth(1)
        .and_then(|p| p.parse::<u32>().ok())
    else {
        return;
    };
    let Some(expected) = crate::segments::expected_names(layout, engine, chapter) else {
        return;
    };
    let store = bm_core::segments::LocalStore::new(layout.clone());
    for u in files {
        let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &u.b64)
        else {
            continue;
        };
        if !(1000..=bm_core::assemble::MAX_SEGMENT_BYTES).contains(&bytes.len()) {
            continue;
        }
        if !expected.contains(&u.name) {
            continue;
        }
        let _ = bm_core::segments::SegmentStore::put(&store, engine, chapter, &u.name, &bytes);
    }
}

#[derive(Deserialize)]
struct SegmentQuery {
    chapter: u32,
    engine: String,
    name: String,
}

/// One rendered unit, uploaded by a non-local worker. The 200 below is the
async fn put_segment(
    State(st): State<Shared>,
    Query(q): Query<SegmentQuery>,
    body: Bytes,
) -> impl IntoResponse {
    let bad = |msg: String| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": msg})),
        )
    };
    if !(1000..=bm_core::assemble::MAX_SEGMENT_BYTES).contains(&body.len()) {
        return bad(format!(
            "segment {} is {} bytes, want 1001..={}",
            q.name,
            body.len(),
            bm_core::assemble::MAX_SEGMENT_BYTES
        ));
    }
    let (layout, engine) = {
        let inner = st.lock().await;
        (inner.layout.clone(), inner.settings.engine.clone())
    };
    if q.engine != engine {
        return bad(format!(
            "engine {:?} is not this run's {engine:?}",
            q.engine
        ));
    }
    let Some(expected) = crate::segments::expected_names(&layout, &engine, q.chapter) else {
        return bad(format!("chapter {} cannot be planned here", q.chapter));
    };
    if !expected.contains(&q.name) {
        return bad(format!(
            "{} is not an expected file for chapter {}",
            q.name, q.chapter
        ));
    }
    let store = bm_core::segments::LocalStore::new(layout);
    match bm_core::segments::SegmentStore::put(&store, &engine, q.chapter, &q.name, &body) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({"ok": true, "bytes": body.len()})),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                serde_json::json!({"ok": false, "error": format!("storing {} failed: {e:#}", q.name)}),
            ),
        ),
    }
}

/// One rendered unit, pulled by a merge worker that does not hold it.
async fn get_segment(State(st): State<Shared>, Query(q): Query<SegmentQuery>) -> impl IntoResponse {
    let fail = |code: StatusCode, msg: String| {
        (code, Json(serde_json::json!({"ok": false, "error": msg}))).into_response()
    };
    let (layout, engine) = {
        let inner = st.lock().await;
        (inner.layout.clone(), inner.settings.engine.clone())
    };
    if q.engine != engine {
        return fail(
            StatusCode::BAD_REQUEST,
            format!("engine {:?} is not this run's {engine:?}", q.engine),
        );
    }
    let Some(expected) = crate::segments::expected_names(&layout, &engine, q.chapter) else {
        return fail(
            StatusCode::NOT_FOUND,
            format!("chapter {} cannot be planned here", q.chapter),
        );
    };
    if !expected.contains(&q.name) {
        return fail(
            StatusCode::NOT_FOUND,
            format!(
                "{} is not an expected file for chapter {}",
                q.name, q.chapter
            ),
        );
    }
    match std::fs::read(layout.seg_dir(&engine, q.chapter).join(&q.name)) {
        Ok(bytes) if bytes.len() > 1000 => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "audio/wav")],
            bytes,
        )
            .into_response(),
        _ => fail(
            StatusCode::NOT_FOUND,
            format!("{} is not on this box yet", q.name),
        ),
    }
}

async fn add_machine(State(st): State<Shared>, Json(m): Json<Machine>) -> impl IntoResponse {
    let mut inner = st.lock().await;
    let addr = m.addr.clone();
    let mut m = m;
    // A bind without a stored handle shows the address, like register.
    if m.name.is_empty() {
        m.name = inner.box_name(&addr, &addr);
    }
    // Binding the box again is what un-forgets it: a `:drop`'s refusal is
    // cleared here, so an operator can always add a box back by address.
    inner.dropped.remove(&addr);
    inner.machines.insert(addr.clone(), m);
    // Operator bind: config goes to machines.json, runtime stays in the ledger.
    inner.persist_box(&addr, &addr);
    inner.save();
    Json(serde_json::json!({"ok": true}))
}

#[derive(Deserialize)]
struct AddrQuery {
    addr: String,
}

/// TUI-driven machine phase transitions (provisioning / error / note) while a
#[derive(Deserialize)]
struct MachineStateUpdate {
    addr: String,
    state: MachineState,
    #[serde(default)]
    note: String,
    /// A whole new work policy for this machine, when the request carries one.
    #[serde(default)]
    task_policy: Option<Vec<bm_proto::TaskPref>>,
}

async fn set_machine_state(
    State(st): State<Shared>,
    Json(u): Json<MachineStateUpdate>,
) -> impl IntoResponse {
    let mut inner = st.lock().await;
    match inner.machines.get_mut(&u.addr) {
        Some(m) => {
            // Through `set_state` so the transition is stamped: the pane can
            m.set_state(u.state);
            if !u.note.is_empty() {
                // State flows rewrite the note freely, but an EC2 instance id
                m.note = bm_core::provision::preserve_ec2_id(&m.note, &u.note);
            }
            if let Some(p) = &u.task_policy {
                m.task_policy = Some(p.clone());
            }
            let addr = u.addr.clone();
            inner.persist_box(&addr, &addr);
            inner.save();
            Json(serde_json::json!({"ok": true}))
        }
        None => {
            Json(serde_json::json!({"ok": false, "error": format!("unknown machine {}", u.addr)}))
        }
    }
}

/// Replace one machine's work policy. Separate from `set_machine_state`
#[derive(Deserialize)]
struct TaskPolicyUpdate {
    addr: String,
    task_policy: Vec<bm_proto::TaskPref>,
}

/// Park a box, or wake it up.
#[derive(Deserialize)]
struct AcceptingUpdate {
    addr: String,
    accepting_work: bool,
}

async fn set_accepting_work(
    State(st): State<Shared>,
    Json(u): Json<AcceptingUpdate>,
) -> impl IntoResponse {
    let mut inner = st.lock().await;
    match inner.machines.get_mut(&u.addr) {
        Some(m) => {
            m.accepting_work = u.accepting_work;
            let addr = u.addr.clone();
            inner.persist_box(&addr, &addr);
            inner.save();
            Json(serde_json::json!({"ok": true, "accepting_work": u.accepting_work}))
        }
        None => {
            Json(serde_json::json!({"ok": false, "error": format!("unknown machine {}", u.addr)}))
        }
    }
}

/// The per-box ONNX thread count the TUI's `:threads` edits. `None` clears the
#[derive(Deserialize)]
struct TtsThreadsUpdate {
    addr: String,
    #[serde(default)]
    threads: Option<u16>,
}

async fn set_tts_threads(
    State(st): State<Shared>,
    Json(u): Json<TtsThreadsUpdate>,
) -> impl IntoResponse {
    let mut inner = st.lock().await;
    match inner.machines.get_mut(&u.addr) {
        Some(m) => {
            m.tts_threads = u.threads;
            let addr = u.addr.clone();
            // Config, not runtime: it belongs in machines.json beside the
            inner.persist_box(&addr, &addr);
            inner.save();
            Json(serde_json::json!({"ok": true, "tts_threads": u.threads}))
        }
        None => {
            Json(serde_json::json!({"ok": false, "error": format!("unknown machine {}", u.addr)}))
        }
    }
}

async fn set_task_policy(
    State(st): State<Shared>,
    Json(u): Json<TaskPolicyUpdate>,
) -> impl IntoResponse {
    let mut inner = st.lock().await;
    match inner.machines.get_mut(&u.addr) {
        Some(m) => {
            m.task_policy = Some(u.task_policy.clone());
            let addr = u.addr.clone();
            // Config, not runtime: the policy belongs in machines.json beside
            inner.persist_box(&addr, &addr);
            inner.save();
            Json(serde_json::json!({"ok": true}))
        }
        None => {
            Json(serde_json::json!({"ok": false, "error": format!("unknown machine {}", u.addr)}))
        }
    }
}

/// Reconcile EC2-launched boxes with the address they carry now. Reads the
async fn relink(State(st): State<Shared>) -> impl IntoResponse {
    let root = { st.lock().await.layout.root.clone() };
    let pool = tokio::task::spawn_blocking(move || crate::aws_ops::pool(&root)).await;
    match pool {
        Ok(Ok((_cfg, instances))) => {
            let mut inner = st.lock().await;
            let lines = inner.relink_drifted(&instances);
            for l in &lines {
                inner.push_event("info", l.clone());
            }
            Json(serde_json::json!({"ok": true, "lines": lines}))
        }
        Ok(Err(e)) => Json(serde_json::json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => {
            Json(serde_json::json!({"ok": false, "error": format!("relink task failed: {e}")}))
        }
    }
}

/// `:cloud reap`: give every stuck delete a fresh set of attempts and run the
/// sweep now, instead of waiting for its minute.
async fn cloud_reap(State(st): State<Shared>) -> impl IntoResponse {
    let (line, root) = {
        let mut inner = st.lock().await;
        (inner.retry_intents(), inner.layout.root.clone())
    };
    // The sweep files its own events; the lines are for the caller's job log.
    let lines = crate::cloud::sweep(st, root).await;
    Json(serde_json::json!({"ok": true, "line": line, "lines": lines}))
}

async fn drop_machine(State(st): State<Shared>, Query(q): Query<AddrQuery>) -> impl IntoResponse {
    let mut inner = st.lock().await;
    let line = inner.drop_machine(&q.addr);
    Json(serde_json::json!({"ok": true, "line": line}))
}

/// `dispatch`'s enqueue: the **remainder** of the authored range, and nothing
pub(crate) async fn enqueue_remainder(st: &Shared, go: bool) -> Option<String> {
    if !go {
        return None;
    }
    let mut inner = st.lock().await;
    let (from, to, _) = inner.remaining()?;
    if inner.tasks.is_empty() {
        return Some(
            "nothing is queued yet — `:translate <start> <count>` sets the range up first"
                .to_string(),
        );
    }
    let count = to - from + 1;
    inner.reconcile(from, count);
    let (crawls, digests) = inner.enqueue_translate(from, count);
    Some(format!(
        "{crawls} crawls + {digests} digests queued for ch{from}..{to}"
    ))
}

/// What `/api/state` sends, owning what it names so the body is serialized
/// **after** the state lock is dropped: a whole book's task list is megabytes,
/// and building it while holding the lock parked every heartbeat behind the
/// dashboard's 800 ms poll.
#[derive(serde::Serialize)]
struct StateDoc {
    tasks: Vec<Task>,
    machines: Vec<Machine>,
    beats: Vec<Heartbeat>,
    counts: std::collections::HashMap<String, std::collections::HashMap<String, usize>>,
    /// Per-worker per-stage completions plus per-stage task averages
    stats: serde_json::Value,
    /// Settings ride along so the TUI can prefill prompts with the values
    settings: bm_core::config::Settings,
    /// Scheduler events (task done/fail, retry, orphan reap, …) surfaced in
    events: Vec<crate::state::EventRecord>,
    /// The exclusive-write queue, when an operator has parked one: the
    exclusive: serde_json::Value,
    /// Whether anything is being handed out at all, and where the authored
    /// range stands. The footer says so while held — "held · ch4..100 ·
    /// 3 done, 97 to go — :go" — because neither is visible from the task
    dispatch: DispatchDoc,
    /// Cloud deletes still owed: `:up` refuses while one is, because the
    /// provider has not released the capacity it frees yet.
    pending_deletes: usize,
    /// This host's engine model state.
    model: ModelStatus,
}

#[derive(serde::Serialize)]
struct DispatchDoc {
    held: bool,
    span: String,
    remaining: Option<(u32, u32, u32)>,
}

async fn state(State(st): State<Shared>) -> Json<StateDoc> {
    let inner = st.lock().await;
    // Cloning the rows is a few milliseconds; the serialize they feed is 4 MB
    // and happens outside the lock.
    Json(StateDoc {
        tasks: inner.tasks.values().cloned().collect(),
        machines: inner.machines.values().cloned().collect(),
        beats: inner.beats.values().cloned().collect(),
        counts: inner.counts(),
        stats: inner.stats.summary(),
        settings: inner.settings.clone(),
        events: inner.recent_events(100).into_iter().cloned().collect(),
        exclusive: serde_json::to_value(inner.exclusive_snapshot()).unwrap_or_default(),
        dispatch: DispatchDoc {
            held: inner.dispatch_held,
            span: inner.remaining_line(),
            remaining: inner.remaining(),
        },
        pending_deletes: inner.intents_pending(),
        model: inner.layout.host_model_status(),
    })
}

/// The voice picker's whole data model in one call: roster + cast + speakers.
async fn roster(State(st): State<Shared>) -> Json<Roster> {
    // The speaker list walks every script in the book (~15ms on a big one), so
    // it is built from a lock-free twin instead of under the scheduler's mutex:
    // an offer must never wait on a picker's fetch.
    let (layout, settings, cast) = {
        let inner = st.lock().await;
        (
            inner.layout.clone(),
            inner.settings.clone(),
            inner.cast_snapshot(),
        )
    };
    let engine = settings.engine.clone();
    let characters = Inner::new(layout.clone(), settings).known_characters();
    Json(build_roster(&layout, &engine, characters, cast).await)
}

pub fn router(st: Shared) -> Router {
    Router::new()
        .route("/api/register", post(register))
        .route("/api/heartbeat", post(heartbeat))
        .route("/api/task", get(task))
        .route("/api/complete", post(complete))
        .route("/api/segment", post(put_segment).get(get_segment))
        .route("/api/machines", post(add_machine))
        .route("/api/machines", delete(drop_machine))
        .route("/api/machines/state", post(set_machine_state))
        .route("/api/machines/policy", post(set_task_policy))
        .route("/api/machines/accepting", post(set_accepting_work))
        .route("/api/machines/tts-threads", post(set_tts_threads))
        .route("/api/relink", post(relink))
        .route("/api/op", post(op))
        .route("/api/cloud/reap", post(cloud_reap))
        .route("/api/state", get(state))
        .route("/api/roster", get(roster))
        .route("/api/model/grant", post(model_grant))
        .route("/api/model/file/{id}/{file}", get(model_file))
        // Merge reports carry base64 mp3s (~7MB); the 2MB default would 413 them.
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state(st)
}

// Silence the unused-import warning until M6 operations need TaskRequest.
#[allow(dead_code)]
fn _task_req_is_part_of_the_protocol(_r: TaskRequest) {}

#[cfg(test)]
mod segment_tests;
#[cfg(test)]
mod tests;

pub(crate) mod offline;
#[allow(unused_imports)]
pub(crate) use offline::{offline_remix, offline_sound_changed, offline_swap};
#[allow(unused_imports)]
pub(crate) use roster::{build_roster, local_roster};
#[allow(unused_imports)]
pub(crate) use sidecar::{ensure_sidecar, op_preview_voice, op_segment};
pub(crate) mod ops;
pub(crate) use ops::op;
pub(crate) mod roster;
pub(crate) mod sidecar;
