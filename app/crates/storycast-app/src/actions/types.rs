//! Control-plane UI update and cache types.

use super::*;

/// Severity tone for client-side log messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusTone {
    Info,
    Working,
    Ok,
    Error,
}

/// Full snapshot fetched off the UI thread.
pub(crate) struct FetchedSnapshot {
    pub epoch: u64,
    pub workers_seq: u64,
    pub health: Option<bm_protocol::HealthResponse>,
    pub join_info: Option<crate::client::JoinInfo>,
    pub workers: Vec<bm_protocol::WorkerSummary>,
    pub configured_workers: Vec<bm_protocol::ConfiguredWorker>,
    pub settings: serde_json::Value,
    pub chapters: Vec<crate::client::ChapterSummary>,
    pub logs: Vec<bm_protocol::LogRecord>,
    pub packs: Vec<bm_protocol::CatalogEntry>,
    pub preflight: Option<bm_protocol::PreflightReport>,
    pub characters: Vec<crate::client::CharacterSummary>,
    pub voices: Vec<crate::client::VoiceInfo>,
    pub scripts: Vec<crate::client::ScriptEntry>,
    pub segments: Option<crate::client::SegmentPage>,
    pub url: String,
    pub sse_client: ConductorClient,
}

/// Async result delivered back to the GPUI UI thread without blocking.
pub(crate) enum UiUpdate {
    HostTest(ui::add_worker::HostTestState),
    LoadingStep(u64, String),
    Status(StatusTone, String),
    ChaptersError {
        epoch: u64,
        msg: String,
    },
    ProvisionFailed {
        alias: String,
        msg: String,
    },
    RetryFinished(usize),
    RetryFailed {
        ordinal: usize,
        msg: String,
    },
    DeviceWorkerStarted {
        generation: u64,
        tunnel_pid: Option<u32>,
        pid: u32,
    },
    ProvisionSucceeded {
        alias: String,
        msg: String,
    },
    DeviceWorkerExited {
        pid: u32,
        msg: String,
    },
    RefreshConfigured,
    SnapshotLoaded(Box<FetchedSnapshot>),
    PreflightLoaded(bm_protocol::PreflightReport),
    PackInstalled {
        kind: bm_protocol::PackKind,
        id: String,
    },
    SettingsSaved(serde_json::Value),
    ProvidersLoaded(Vec<crate::client::ProviderInfo>),
    ProvidersLoadFailed(String),
    ProviderSaved(crate::client::ProviderInfo),
    ProviderDeleted(String),
    ProviderDeleteFailed { id: String, msg: String },
    ModelsSaved(serde_json::Value),
    ProviderTestDone {
        id: String,
        result: crate::client::ProviderTestResult,
    },
    ProviderModelsLoaded {
        id: String,
        response: crate::client::ProviderModelsResponse,
    },
    ProviderModelSearchLoaded(crate::client::ProviderModelsResponse),
    ProviderModelSearchFailed(String),
    ProviderModelsFailed { id: String, msg: String },
    PickerModelsLoaded {
        provider: String,
        response: crate::client::ProviderModelsResponse,
    },
    PickerModelsFailed { provider: String, msg: String },
    ProviderHealthCleared,
    StatsLoaded(serde_json::Value),
    StatsLoadFailed(String),
    RunState(String),
    WorkerUpdated(bm_protocol::WorkerSummary),
    SegmentsLoaded(crate::client::SegmentPage),
    SegmentsAppended(crate::client::SegmentPage),
    CompositionLoaded(crate::client::ChapterComposition),
    CompositionFailed {
        chapter_id: String,
        msg: String,
    },
    AuditionReady {
        line_key: String,
        title: String,
        subtitle: String,
        path: PathBuf,
        duration: Option<std::time::Duration>,
    },
    AuditionFailed {
        line_key: String,
        msg: String,
    },
    ImpactReady {
        label: String,
        op: PendingCastOp,
        impact: crate::client::ImpactPreview,
    },
    CastApplied(String),
    LivePacksLoaded(Vec<bm_protocol::CatalogEntry>),
    AudioReady {
        title: String,
        subtitle: String,
        path: PathBuf,
        duration: Option<std::time::Duration>,
    },
    RemoteConnected {
        from_modal: bool,
        entry: crate::app_config::RemoteConductor,
        client: ConductorClient,
        tunnel: Option<crate::remote_tunnel::SshTunnel>,
    },
    RemoteOffline {
        from_modal: bool,
        entry: crate::app_config::RemoteConductor,
    },
    RemoteConnectFailed {
        from_modal: bool,
        msg: String,
    },
    RemoteWorkspacesFound {
        host: String,
        entries: Vec<crate::remote_tunnel::RemoteWorkspaceEntry>,
    },
    RemoteWorkspacesFailed {
        host: String,
        msg: String,
    },
    RemoteBmMissing {
        from_modal: bool,
        entry: crate::app_config::RemoteConductor,
    },
    BmInstallDone {
        msg: String,
    },
    BmInstallFailed {
        msg: String,
    },
}

/// In-memory cache of a previously opened workspace so switching back is instant.
pub(crate) struct CachedWorkspace {
    pub(crate) snapshot: WorkspaceSnapshot,
    pub(crate) selected_entity: Option<EntityRef>,
    pub(crate) selected_character_id: Option<String>,
}

/// Pending cast mutation confirmed by the user after viewing dry-run impact.
#[derive(Debug, Clone)]
pub(crate) enum PendingCastOp {
    ReplaceVoice { character_id: String, voice: String },
    Merge { from: String, into: String },
}
