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

/// Core snapshot fetched in parallel off the UI thread (heavy tabs load lazily on demand).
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
    pub preflight: Option<bm_protocol::PreflightReport>,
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
    LocalStoreStats {
        bm_path: Option<PathBuf>,
        preview_bytes: u64,
    },
    CastIndexLoaded {
        epoch: u64,
        characters: Vec<crate::client::CharacterSummary>,
        voices: Vec<crate::client::VoiceInfo>,
    },
    VoicesLoaded {
        epoch: u64,
        voices: Vec<crate::client::VoiceInfo>,
    },
    PacksLoaded {
        epoch: u64,
        packs: Vec<bm_protocol::CatalogEntry>,
    },
    ScriptsLoaded {
        epoch: u64,
        scripts: Vec<crate::client::ScriptEntry>,
    },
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
    SegmentsLoaded {
        epoch: u64,
        page: crate::client::SegmentPage,
    },
    SegmentsAppended {
        epoch: u64,
        page: crate::client::SegmentPage,
    },
    CompositionLoaded {
        epoch: u64,
        composition: crate::client::ChapterComposition,
    },
    CompositionFailed {
        chapter_id: String,
        msg: String,
    },
    StagesLoaded {
        epoch: u64,
        stages: crate::client::ChapterStages,
    },
    StagesFailed {
        chapter_id: String,
        msg: String,
    },
    ManualPromptLoaded {
        prompt: crate::client::ManualPromptResponse,
    },
    ManualPromptFailed {
        msg: String,
    },
    ManualSubmitDone {
        chapter_id: String,
        resp: crate::client::ManualSubmitResponse,
    },
    ManualSubmitFailed {
        msg: String,
    },
    RetakeDone {
        chapter_id: String,
        msg: String,
    },
    AuditionReady {
        line_key: String,
        gen: u64,
        path: PathBuf,
        duration: Option<std::time::Duration>,
    },
    AuditionFailed {
        line_key: String,
        gen: u64,
        msg: String,
    },
    VoiceStudioImpactReady {
        character_id: String,
        voice: String,
        impact: crate::client::ImpactPreview,
    },
    CastMergeImpactReady {
        from_id: String,
        into_id: String,
        impact: crate::client::ImpactPreview,
    },
    CastApplied(String),
    LivePacksLoaded(Vec<bm_protocol::CatalogEntry>),
    PackDetailLoaded {
        key: String,
        detail: crate::client::PackDetail,
    },
    AudioReady {
        gen: u64,
        path: PathBuf,
        duration: Option<std::time::Duration>,
    },
    ScoreReady {
        gen: u64,
        score_bytes: Vec<u8>,
        duration: Option<std::time::Duration>,
        base_url: String,
        auth_token: String,
        cache_dir: PathBuf,
    },
    AudioFailed {
        gen: u64,
        msg: String,
    },
    RemoteConnected {
        epoch: u64,
        from_modal: bool,
        entry: crate::app_config::RemoteConductor,
        client: ConductorClient,
        tunnel: Option<crate::remote_tunnel::SshTunnel>,
    },
    RemoteOffline {
        epoch: u64,
        from_modal: bool,
        entry: crate::app_config::RemoteConductor,
    },
    RemoteConnectFailed {
        epoch: u64,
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
        epoch: u64,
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
