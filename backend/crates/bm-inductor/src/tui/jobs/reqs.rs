use super::*;

/// What `:workspace` was asked to do. Parsed at submit, so the prompt can
#[derive(Debug)]
pub(crate) enum WorkspaceReq {
    List,
    Use(String),
    New {
        name: String,
        profile: Option<String>,
        /// Built by the guided create flow: the crawler to seed the book with.
        crawler: Option<bm_core::preset::CrawlerSetup>,
    },
}

/// What `:profile` was asked to do.
#[derive(Debug)]
pub(crate) enum ProfileReq {
    List,
    /// `unpack`, replaces the live `assets/` + `prompts/` trees.
    Load(String),
    /// Bundle the live tree into `profiles/<name>.tar.zst`.
    Pack(String),
}

/// What a `:up` asked for, kept together so the job takes a request, not a flag.
#[derive(Debug, Clone)]
pub(crate) struct LaunchReq {
    pub(crate) provider: bm_core::cloud::Provider,
    pub(crate) count: u32,
    pub(crate) ttl_minutes: Option<u32>,
    pub(crate) strict: bool,
    /// `--from-machine`: push the packs from here instead of requiring them
    /// to be published first.
    pub(crate) from_machine: bool,
}

/// What a `:down` was pointed at.
#[derive(Debug, Clone)]
pub(crate) struct DownReq {
    pub(crate) provider: bm_core::cloud::Provider,
    pub(crate) ids: Vec<String>,
    /// The registry rows to match the provider ids against.
    pub(crate) machines: Vec<Machine>,
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // boxed at every send site (`Job::Tracked`); the variants are construction-time only
pub(crate) enum Job {
    Tracked {
        id: u64,
        job: Box<Job>,
    },
    /// Long SSH/rsync flow for exactly one box, executed off the UI task.
    Provision {
        layout: bm_core::Layout,
        api: String,
        machine: Machine,
        force: bool,
        /// False for a `:B` catch-up: reuse the staged agent instead of
        /// rebuilding a stale one.
        rebuild_agent: bool,
        settings_key: Option<String>,
        cancel: Option<Arc<AtomicBool>>,
    },
    AddMachine {
        api: String,
        http: reqwest::Client,
        m: Machine,
    },
    /// Start the local backend, then run a range on it once live.
    StartBackend {
        layout: bm_core::Layout,
        api: String,
        api_up: bool,
        start: u32,
        count: u32,
        enqueue: bool,
        machines: Vec<Machine>,
        cancel: Arc<AtomicBool>,
        settings_key: Option<String>,
    },
    /// Stop everything: the local backend by PID file, strays by sweep, and
    StopBackend {
        layout: bm_core::Layout,
        machines: Vec<Machine>,
        api: String,
        settings_key: Option<String>,
    },
    /// Local file work: copy a clip into `refs/`, tag it from its filename,
    AddSample {
        layout: bm_core::Layout,
        path: String,
        name: Option<String>,
        tags: Option<Vec<String>>,
        /// Boxes to push the baked voice to once enrolled, without a full
        /// provision. Unreachable ones keep the old path: the next `:prov`
        /// covers them.
        machines: Vec<Machine>,
        settings_key: Option<String>,
    },
    /// Deregister a machine. Idempotent, so it needs no confirmation beyond
    DropMachine {
        api: String,
        http: reqwest::Client,
        addr: String,
    },
    Op {
        api: String,
        http: reqwest::Client,
        req: OpRequest,
        layout: bm_core::Layout,
    },
    LoadRoster {
        api: String,
        http: reqwest::Client,
        layout: bm_core::Layout,
    },
    /// One `/api/state` read for the `r` key: the poller's fetch shape, but
    /// asked for now instead of at the next tick.
    RefreshState {
        api: String,
        http: reqwest::Client,
    },
    /// Read every `data/script-*.json` and index the lines by speaker.
    LoadLines {
        layout: bm_core::Layout,
    },
    /// Read the three sound-design registries, the scene map and every script,
    LoadSounds {
        layout: bm_core::Layout,
    },
    /// Serve one already-rendered segment from the local checkout: the
    Segment {
        layout: bm_core::Layout,
        character: String,
        voice: String,
        /// Exact sentence wanted; empty means any rendered segment.
        text: String,
        /// Sentence to skip when picking any rendered segment.
        skip: String,
    },
    /// Synthesize one line on this machine: the disconnected form of
    PreviewLocal {
        layout: bm_core::Layout,
        voice: String,
        text: String,
    },
    /// Download the local engine's model bundle from `models_release`.
    DownloadModels {
        layout: bm_core::Layout,
    },
    /// List, switch or create a workspace. Switching moves the pointer the
    Workspace {
        layout: bm_core::Layout,
        api: String,
        req: WorkspaceReq,
    },
    /// List, load or pack a profile bundle. `tools/profile.sh` does the tar +
    Profile {
        layout: bm_core::Layout,
        api: String,
        req: ProfileReq,
    },
    /// What the account holds: one read-only `describe-instances`, handed to
    AwsPool {
        root: std::path::PathBuf,
        api: String,
        http: reqwest::Client,
    },
    /// Save one machine's work policy: which stages it may run and in what
    SaveTaskPolicy {
        api: String,
        http: reqwest::Client,
        addr: String,
        task_policy: Vec<bm_proto::TaskPref>,
    },
    /// Park a machine, or wake it up: one bool of operator intent.
    SetAccepting {
        api: String,
        http: reqwest::Client,
        addr: String,
        accepting_work: bool,
    },
    /// Set one box's TTS sidecar thread count (`:threads`).
    SetTtsThreads {
        api: String,
        http: reqwest::Client,
        addr: String,
        threads: Option<u16>,
    },
    /// Report a digest the operator performed by hand.
    ManualDigest {
        api: String,
        http: reqwest::Client,
        chapter: u32,
        script: serde_json::Value,
        delta: serde_json::Value,
    },
    /// Turn digest work off, or back on, across every machine.
    DigestPolicy {
        api: String,
        http: reqwest::Client,
        layout: bm_core::Layout,
        /// `(addr, that machine's stored policy)`; `None` is "no policy", which
        machines: Vec<(String, Option<Vec<bm_proto::TaskPref>>)>,
        /// `true` puts the snapshot back; `false` takes one and disables digest.
        restore: bool,
    },
    /// Re-point a box whose EC2 public IP drifted (stop/start, spot relaunch)
    RelinkMachine {
        layout: bm_core::Layout,
        api: String,
        http: reqwest::Client,
        /// The registry record as the operator selected it, its note carries
        machine: Machine,
    },
    /// Store the app's IAM user from the console's CSV, off the UI thread.
    AwsLogin {
        root: std::path::PathBuf,
        csv: std::path::PathBuf,
    },
    /// Read the account and write the pool definition: AMI, subnet, security
    AwsDiscover {
        root: std::path::PathBuf,
        args: crate::aws_ops::DiscoverArgs,
    },
    /// Store the InstaBox workspace key, off the UI thread: the proof is two
    /// HTTP calls, and a blocked one must not freeze the dashboard.
    IbxLogin {
        root: std::path::PathBuf,
        /// Empty clears the key, which is how the provider is turned off.
        key: String,
    },
    /// Launch boxes on one provider, stream the lines, then **link what came
    /// back** into the registry.
    CloudUp {
        root: std::path::PathBuf,
        api: String,
        http: reqwest::Client,
        req: LaunchReq,
    },
    /// Terminate explicit provider ids, stream the lines, then take the boxes
    /// they were off the registry — a terminated box cannot come back, so its
    /// record has nothing left to describe.
    CloudDown {
        root: std::path::PathBuf,
        layout: bm_core::Layout,
        api: String,
        http: reqwest::Client,
        req: DownReq,
    },
    /// Retry the cloud deletes that kept failing (`:cloud reap`), and run the
    /// sweep now instead of at its next minute.
    CloudReap {
        api: String,
        http: reqwest::Client,
    },
    /// List what one LLM provider serves (`GET {base}/models`), off the UI
    LlmModels {
        provider: String,
        kind: String,
        base_url: String,
        key: String,
    },
    /// Point one stage folder somewhere else and take the files along: holds
    /// distribution, waits for the work in flight, moves, saves, resumes.
    MoveStageDir {
        layout: bm_core::Layout,
        api: String,
        http: reqwest::Client,
        kind: bm_core::stage_dir::StageDir,
        /// As typed, for re-planning when the job actually starts.
        raw: String,
    },
}

impl Job {
    pub(crate) fn bare(&self) -> &Job {
        let mut job = self;
        while let Job::Tracked { job: inner, .. } = job {
            job = inner;
        }
        job
    }

    pub(crate) fn into_bare(mut self) -> Job {
        while let Job::Tracked { job, .. } = self {
            self = *job;
        }
        self
    }

    pub(crate) fn label(&self) -> String {
        match self.bare() {
            Job::Provision { machine, .. } => return format!("provision {}", machine.handle()),
            Job::AddMachine { .. } => "add machine",
            Job::StartBackend { .. } => "start backend",
            Job::StopBackend { .. } => "stop backend",
            Job::AddSample { .. } => "add sample",
            Job::DropMachine { .. } => "drop machine",
            Job::CloudReap { .. } => "reap cloud deletes",
            Job::RelinkMachine { .. } => "relink machine",
            Job::SaveTaskPolicy { .. } => "save task policy",
            Job::SetAccepting {
                accepting_work: false,
                ..
            } => "park machine",
            Job::SetAccepting { .. } => "wake machine",
            Job::SetTtsThreads { .. } => "set tts threads",
            Job::ManualDigest { .. } => "report manual digest",
            Job::DigestPolicy { restore, .. } => {
                if *restore {
                    "digest policy: restore"
                } else {
                    "digest policy: off"
                }
            }
            Job::Op { req, .. } => req.op.as_str(),
            Job::LoadRoster { .. } => "load roster",
            Job::RefreshState { .. } => "refresh state",
            Job::LoadLines { .. } => "index audition lines",
            Job::LoadSounds { .. } => "load sound design",
            Job::Segment { .. } => "local segment",
            Job::PreviewLocal { .. } => "preview voice (local)",
            Job::DownloadModels { .. } => "download TTS model",
            Job::Workspace { req, .. } => match req {
                WorkspaceReq::List => "list workspaces",
                WorkspaceReq::Use(_) => "switch workspace",
                WorkspaceReq::New { .. } => "create workspace",
            },
            Job::Profile { req, .. } => match req {
                ProfileReq::List => "list profiles",
                ProfileReq::Load(_) => "load profile",
                ProfileReq::Pack(_) => "pack profile",
            },
            Job::AwsPool { .. } => "aws pool",
            Job::CloudUp { req, .. } => return format!("{} up", req.provider),
            Job::CloudDown { req, .. } => return format!("{} down", req.provider),
            Job::AwsLogin { .. } => "aws login",
            Job::AwsDiscover { .. } => "aws discover",
            Job::IbxLogin { .. } => "instabox login",
            Job::LlmModels { provider, .. } => return format!("fetch {provider} models"),
            Job::MoveStageDir { kind, .. } => return format!("move {} folder", kind.label()),
            Job::Tracked { .. } => unreachable!(),
        }
        .to_string()
    }

    /// What the job is *doing*, in its own terms: the row's starting activity,
    /// and what it comes back to when a job streams no lines of its own.
    pub(crate) fn detail(&self) -> String {
        match self.bare() {
            Job::Provision { machine, .. } => format!("provisioning {}", machine.handle()),
            Job::AddMachine { m, .. } => format!("adding {}", m.handle()),
            Job::RelinkMachine { machine, .. } => format!("relinking {}", machine.handle()),
            Job::DropMachine { addr, .. } => format!("dropping {addr}"),
            Job::SaveTaskPolicy { addr, .. } => format!("saving work policy for {addr}"),
            Job::SetAccepting {
                addr,
                accepting_work,
                ..
            } => format!(
                "{} {addr}",
                if *accepting_work { "waking" } else { "parking" }
            ),
            Job::SetTtsThreads { addr, .. } => format!("tts threads for {addr}"),
            Job::CloudUp { req, .. } => {
                format!("launching {} {} box(es)", req.count, req.provider)
            }
            Job::CloudDown { req, .. } => {
                format!("terminating {} {} box(es)", req.ids.len(), req.provider)
            }
            Job::CloudReap { .. } => "retrying the deletes it owes".to_string(),
            Job::AwsPool { .. } | Job::AwsDiscover { .. } => "reading the EC2 account".to_string(),
            Job::AwsLogin { .. } => "checking the EC2 credentials".to_string(),
            Job::IbxLogin { .. } => "checking the InstaBox key".to_string(),
            Job::StartBackend {
                count, machines, ..
            } => format!(
                "starting {count} worker(s) across {} box(es)",
                machines.len()
            ),
            Job::StopBackend { machines, .. } => {
                format!("stopping {} box(es)", machines.len())
            }
            Job::AddSample { name, path, .. } => {
                let what = name
                    .clone()
                    .or_else(|| path.rsplit('/').next().map(str::to_string))
                    .unwrap_or_default();
                format!("adding sample {what}")
            }
            Job::LlmModels { provider, .. } => format!("reading {provider} models"),
            Job::DownloadModels { layout, .. } => {
                format!("downloading the {} TTS model", layout.engine)
            }
            Job::MoveStageDir { kind, .. } => format!("moving the {} folder", kind.label()),
            // The row already says which op and which stage column; what it
            // cannot say is the chapter, and that is the whole question.
            Job::Op { req, .. } => {
                let mut what = req.op.as_str().to_string();
                if let Some(stage) = req.stage {
                    what.push_str(&format!(" {}", stage.as_str()));
                }
                if let Some(chapter) = req.chapter {
                    what.push_str(&format!(" ch.{chapter}"));
                }
                what
            }
            other => other.label(),
        }
    }

    /// What this job needs to itself for its whole life.
    pub(crate) fn resources(&self) -> Vec<Res> {
        match self.bare() {
            // One cluster, one lifecycle: `B` and `X` must never interleave,
            Job::StartBackend { .. } | Job::StopBackend { .. } => vec![Res::Cluster],
            // Per box, not per fleet: two boxes provision independently, and a
            // second push at the same box waits for the first.
            Job::Provision { machine, .. } => vec![Res::Box(machine.addr.clone())],
            // The box's *record* has more than one writer: the push above, and
            // binding, dropping, re-pointing or editing it. They all take the
            // box's lane, so a `:drop` clicked mid-`:prov` waits for the push
            // instead of racing the POST that is about to re-add the machine.
            Job::DropMachine { addr, .. }
            | Job::SaveTaskPolicy { addr, .. }
            | Job::SetAccepting { addr, .. }
            | Job::SetTtsThreads { addr, .. } => vec![Res::Box(addr.clone())],
            Job::AddMachine { m, .. } => vec![Res::Box(m.addr.clone())],
            Job::RelinkMachine { machine, .. } => vec![Res::Box(machine.addr.clone())],
            // These read-modify-write `.bm/aws/` and the account it names.
            Job::CloudUp {
                req:
                    LaunchReq {
                        provider: bm_core::cloud::Provider::Aws,
                        ..
                    },
                ..
            }
            | Job::CloudDown {
                req:
                    DownReq {
                        provider: bm_core::cloud::Provider::Aws,
                        ..
                    },
                ..
            }
            | Job::AwsLogin { .. }
            | Job::AwsDiscover { .. } => vec![Res::Aws],
            // It holds distribution and rewrites where the stages look, so
            // nothing else may be in flight while the folders move.
            Job::MoveStageDir { .. } => vec![Res::Command, Res::Cluster],
            // Read-only indexes: a roster GET, a hundred file opens, one state
            // fetch. They never queue behind anything.
            Job::LoadRoster { .. }
            | Job::LoadLines { .. }
            | Job::LoadSounds { .. }
            | Job::RefreshState { .. } => vec![],
            // Read-only provider read, and a model download that writes only
            // the engine tree: neither touches the cluster lanes.
            Job::LlmModels { .. } | Job::DownloadModels { .. } => vec![],
            _ => vec![Res::Command],
        }
    }

    /// The one thing worth naming on the jobs screen, or `None`.
    /// is a job that can be *blocked*, and the row says by what: "queued ·
    /// needs box 10.0.0.5" is the answer to "why is this not running".
    pub(crate) fn resource_label(&self) -> Option<String> {
        self.resources()
            .iter()
            .find(|r| !matches!(r, Res::Command))
            .map(Res::label)
    }

    pub(crate) fn fallback_done(&self) -> DoneKind {
        let req = match self.bare() {
            Job::Op { req, .. } => req.clone(),
            Job::Segment { voice, skip, .. } => OpRequest {
                op: Op::Segment,
                voice: Some(voice.clone()),
                skip_text: (!skip.is_empty()).then(|| skip.clone()),
                ..Default::default()
            },
            Job::PreviewLocal { voice, .. } => OpRequest {
                op: Op::PreviewVoice,
                voice: Some(voice.clone()),
                ..Default::default()
            },
            Job::StartBackend { .. } => return DoneKind::StartDone,
            Job::LoadRoster { .. } => return DoneKind::RosterDone,
            Job::LoadLines { .. } => return DoneKind::LinesDone,
            Job::LoadSounds { .. } => return DoneKind::SoundsDone,
            // Both move what the dashboard is reading; the UI re-resolves
            Job::Workspace { .. } | Job::Profile { .. } => return DoneKind::Relayout,
            _ => return DoneKind::Other,
        };
        DoneKind::Op {
            op: req.op,
            key: op_key(&req),
            ok: false,
            voice: req.voice,
            audio_b64: None,
            line_speaker: None,
            line_text: None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum DoneKind {
    RosterDone,
    LinesDone,
    SoundsDone,
    Op {
        op: Op,
        /// The in-flight key this job was dispatched under, so completion frees
        key: String,
        ok: bool,
        voice: Option<String>,
        /// The wav the op rendered, base64, if it rendered one. The TUI writes
        audio_b64: Option<String>,
        /// A book line served audio speaks (segment audition): whose line and
        line_speaker: Option<String>,
        line_text: Option<String>,
    },
    /// Pool changed under the roster: reload it (only if one is showing).
    ReloadRoster,
    /// A backend start sequence finished (backend up, catch-up done or
    StartDone,
    /// A workspace switch or profile load finished: the active workspace,
    Relayout,
    Other,
}

pub(crate) enum Ev {
    /// A `/api/state` read has begun: the footer says what the dashboard is
    /// waiting for instead of showing a still frame.
    PollStart,
    JobStarted(u64),
    JobProgress {
        id: u64,
        text: String,
    },
    JobFinished(u64),
    Log(LogLine),
    Roster(Result<Roster, String>),
    Done(DoneKind),
    /// The inductor's answer to a manual digest report, the line `complete`
    ManualDigest(Result<String, String>),
    /// The answer to a cluster-wide digest-policy change: what happened, or why
    DigestPolicy(Result<String, String>),
    /// The models one provider serves, or why the list never arrived. The
    LlmModels {
        provider: String,
        result: Result<Vec<String>, String>,
    },
    /// A parsed `/api/state` snapshot from the background poller.
    State(Result<crate::tui::app::state::StateSnap, String>),
    /// The backend a `B` job started is up enough to take work: enqueue this.
    BackendLive {
        start: u32,
        count: u32,
    },
    /// The boxes a `B` start still has to catch up, and the flag that can stop
    CatchUp {
        machines: Vec<Machine>,
        cancel: Arc<AtomicBool>,
    },
    /// A machine left the registry: taken off the panes now rather than at the
    /// next poll, which may never come with the inductor down.
    MachineDropped {
        addr: String,
    },
    /// Push a machine's state directly into the TUI's in-memory list.
    MachineUpdate {
        addr: String,
        state: MachineState,
        note: String,
    },
    /// The per-speaker line index, built off the UI thread.
    Lines(Result<std::collections::HashMap<String, Vec<String>>, String>),
    /// The sound-design pools, the scene map and each entry's usage.
    Sounds(Result<Box<crate::tui::sound::SoundData>, String>),
    /// A fresh account listing, or the reason it could not be read. The Cloud
    Cloud(Result<Vec<bm_core::provision::AwsInstance>, String>),
    /// The local model download finished, or why it did not.
    ModelsDownloaded(Result<String, String>),
}

/// Bounded wait for a freshly spawned inductor to answer `/api/state`.
pub(crate) async fn wait_api_live(api: &str, secs: u64) -> bool {
    for _ in 0..secs.max(1) {
        if crate::backend::inductor_up(api).await {
            return true;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    false
}

/// Record one box's phase (`provisioning`, `error`, …) with a note, for the
pub(crate) async fn set_machine_state(
    api: &str,
    layout: &bm_core::Layout,
    addr: &str,
    state: MachineState,
    note: &str,
) {
    let body = serde_json::json!({"addr": addr, "state": state.as_str(), "note": note});
    let url = format!("{}/api/machines/state", api.trim_end_matches('/'));
    if let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    {
        let _ = client.post(&url).json(&body).send().await;
    }
    // Always write the ledger file as well: when the inductor is up the
    let path = layout.ledger();
    let mut doc: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(serde_json::json!({"machines": []}));
    let mut changed = false;
    if let Some(arr) = doc.get_mut("machines").and_then(|m| m.as_array_mut()) {
        if let Some(e) = arr
            .iter_mut()
            .find(|x| x.get("addr").and_then(|a| a.as_str()) == Some(addr))
        {
            e["state"] = serde_json::Value::String(state.as_str().into());
            if !note.is_empty() {
                e["note"] = serde_json::Value::String(note.into());
            }
            changed = true;
        }
    }
    if changed {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&doc).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub(crate) fn op_job(app: &App, http: &reqwest::Client, req: OpRequest) -> Job {
    Job::Op {
        api: app.api.clone(),
        http: http.clone(),
        req,
        layout: app.layout.clone(),
    }
}

/// The verdict for a fetch that never got an answer, from the two facts that
pub(crate) fn unreachable_verdict(api: &str, refused: bool, detail: &str) -> String {
    if refused {
        format!("inductor is down at {api} — :B to start it")
    } else {
        format!("inductor unreachable at {api}: {detail}")
    }
}

/// Fetch `/api/state` once and parse it off the async workers: a whole book's
/// task list is megabytes, and this runs on every poll.
pub(crate) async fn fetch_state(
    http: &reqwest::Client,
    api: &str,
) -> Result<crate::tui::app::state::StateSnap, String> {
    let url = format!("{}/api/state", api.trim_end_matches('/'));
    let raw = match http.get(&url).send().await {
        Ok(r) => r
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("bad state payload: {e}"))?,
        // Which verdict, and why, is `unreachable_verdict`'s business.
        Err(e) => return Err(unreachable_verdict(api, e.is_connect(), &e.to_string())),
    };
    tokio::task::spawn_blocking(move || crate::tui::app::state::parse_state(&raw))
        .await
        .unwrap_or_else(|e| Err(format!("state parse task failed: {e}")))
}

/// Report one line to the event pane.
pub(crate) fn send(tx: &tokio::sync::mpsc::UnboundedSender<Ev>, level: Level, text: String) {
    let _ = tx.send(Ev::Log(LogLine {
        level,
        wall: bm_proto::now_secs(),
        text,
    }));
}

/// The state a failed provision leaves behind.
pub(crate) fn verdict_after_failed_provision(
    was_initializing: bool,
    reachable: bool,
) -> MachineState {
    if was_initializing && !reachable {
        MachineState::Initializing
    } else {
        MachineState::Error
    }
}
