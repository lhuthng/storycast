//! Central UI command bus (`AppAction`) and cloneable `Dispatch` handle.

use crate::audio::PlaybackScope;
use crate::client::{ChapterSummary, SegmentItem};
use crate::entity::{EntityRef, SegmentRef};
use crate::state::{CenterView, FleetLogFilter, PackSource};
use crate::ui::inspector::ChainAction;
use crate::ui::inspectable::TooltipEntry;
use crate::ui::modal::ConfirmModalSpec;
use crate::ui::settings::{
    ModelPickerTarget, ProviderField, SettingsTab, StatsFilterField, WorkspaceField,
};
use bm_protocol::AutoOffPolicy;
use gpui::{ClickEvent, Pixels, Point, Window};
use std::path::PathBuf;
use std::rc::Rc;

/// Every user-initiated action emitted by views, menus, toolbars, and shortcuts.
#[derive(Debug, Clone)]
pub enum AppAction {
    // Workspace & navigation
    OpenWorkspaceDialog,
    SelectRecentWorkspace(PathBuf),
    StartLocalWorkspace(PathBuf),
    BrowseLocalOffline,
    RemoveRecentWorkspace(PathBuf),
    RevealWorkspaceDir(PathBuf),
    RefreshFromLock,
    CancelConnect,
    SetView(CenterView),
    ToggleSidebar,
    ToggleInspector,
    CloseInspector,
    DismissError,

    // Entity selection, modals & confirmation
    Inspect(EntityRef),
    OpenContextMenu {
        target: EntityRef,
        pos: Point<Pixels>,
    },
    RequestConfirm(Box<ConfirmModalSpec>),
    CloseOverlay,
    OpenCommandPalette,
    OpenAddWorker,

    // Remote conductors
    OpenConnectRemote,
    SelectRemoteWorkspace(String),
    ConnectRemoteNow(String),
    StartRemoteNow(String),
    DisconnectRemote(String),
    RemoveRemote(String),

    // Conductor & pipeline transport
    StartConductor,
    DownloadBm,
    ShutdownConductor { shutdown_workers: bool },
    ResumeRun,
    PauseRun,
    StopRun,
    DismissStale,

    // Workers
    ConnectWorker(String),
    DisconnectWorker { worker_id: String, shutdown: bool },
    ToggleDrainWorker(String),
    RecheckWorker(String),
    InstallWorkerEngine {
        worker_id: String,
        engine: Option<String>,
    },
    WakeSavedWorker(String),
    RemoveSavedWorker(String),
    TuneWorker {
        worker_id: String,
        max_jobs: Option<u16>,
        auto_off: Option<AutoOffPolicy>,
    },
    Chain(ChainAction),

    // Chapters & stage/composition modals
    ToggleChapterGroup(String),
    ToggleFailedOnly,
    PlayChapter(ChapterSummary),
    RetryChapter { chapter_id: String, ordinal: usize },
    RedoChapterFrom {
        chapter_id: String,
        ordinal: usize,
        from_step: String,
    },
    RetryAllFailed,
    OpenChapterStagesModal { chapter_id: String, ordinal: usize },
    OpenManualStepModal {
        chapter_id: String,
        ordinal: usize,
        step: String,
    },
    ManualStepSelectPart(u16),
    ManualStepToggleSingleChunk(bool),
    ManualStepSelectChunk(usize),
    ManualStepCopyPrompt,
    ManualStepPasteAnswer,
    ManualStepClearAnswer,
    ManualStepSubmit,
    HoverInspect(Option<TooltipEntry>),
    ClearHoverInspect(String),
    UnpinInspect(String),
    OpenChapterCompositionModal { chapter_id: String, ordinal: usize },
    RetakeSegment { chapter_id: String, line_id: String },

    // Cast Studio & Voice/Merge modals
    SelectCharacter(String),
    PlaySegmentInScope {
        scope: PlaybackScope,
        segment: SegmentItem,
    },
    LoadMoreSegments,
    OpenVoiceStudioForCharacter(String),
    OpenVoiceStudioForSegment(Box<SegmentRef>),
    VoiceStudioSelectPack(String),
    VoiceStudioSelectVoice(String),
    VoiceStudioPlayOriginal,
    VoiceStudioTrySelected,
    VoiceStudioPreviewImpact,
    ApplyVoiceReplace { character_id: String, voice: String },
    OpenCastMergeModal(String),
    CastMergeSelectTarget(String),
    CastMergePreviewImpact,
    ApplyCharacterMerge { from: String, into: String },

    // Fleet log
    ToggleFleetLog,
    ToggleFleetLogTall,
    SetFleetLogFilter(FleetLogFilter),
    ScrollFleetLogBottom,

    // Scripts, packs, settings
    OpenScriptsInEditor,
    OpenFileInEditor(String),
    SetPackSource(PackSource),
    SetPackKindFilter(Option<bm_protocol::PackKind>),
    SelectPack {
        kind: bm_protocol::PackKind,
        id: String,
        version: String,
    },
    PlayPackAudio {
        pack_key: String,
        file_path: String,
    },
    FetchLivePacks,
    PreflightInstallPack {
        kind: bm_protocol::PackKind,
        id: String,
    },
    PreflightRemoveSetting {
        setting: String,
        value: String,
    },
    CycleEditor,
    ToggleKeepAwake,
    ChangeStoreFolder,
    RevealStoreFolder,
    ClearPreviewCache,
    FocusWsField(WorkspaceField),
    SetMixOutputFormat(bm_protocol::MixOutputFormat),
    SetMixOutputQuality(bm_protocol::MixOutputQuality),
    SetMixOutputChannels(u8),
    SetSpeakAudioFormat(bm_protocol::SegmentAudioFormat),
    SetSpeakAudioQuality(bm_protocol::MixOutputQuality),
    SaveWorkspaceSettings,

    // Settings: providers, models, stats
    SetSettingsTab(SettingsTab),
    RefreshProviders,
    OpenProviderForm(Option<String>),
    ProviderFormField(ProviderField),
    ProviderSetKind(String),
    OpenProviderModelSearch,
    ProviderModelQueryField,
    SearchProviderFormModels,
    ProviderPickModel(String),
    ProviderToggleEnabled,
    ProviderClearKeyToggle,
    SaveProviderForm,
    CancelProviderForm,
    TestProvider { id: String, mode: String, model: Option<String> },
    OpenProviderModels(String),
    CloseProviderModels,
    ProviderModelsQueryField,
    RefreshProviderModels,
    AddModelToShortlist(String),
    ClearProviderHealth { id: String, scope: String, model: Option<String> },
    DeleteProvider { id: String, force: bool },
    OpenModelPicker(ModelPickerTarget),
    CloseModelPicker,
    ModelPickerProvider(String),
    ModelPickerQueryField,
    PickerManualField,
    SearchModelPicker { refresh: bool },
    PickModel(String),
    PickManualModel,
    ClearStepModel { step: String, fallback: bool },
    RemoveShortlist(usize),
    SaveModelsSettings,
    RefreshStats,
    StatsFilterField(StatsFilterField),
    ClearStatsFilters,
    DismissModelsError,

    // Shared singleton player
    PlayerToggle,
    PlayerPrev,
    PlayerNext,
    PlayerSeekRatio(f64),
    PlayerCycleSpeed,
    PlayerToggleAutoPlay,
    PlayerToggleLiveScore,
    SetDeviceChatterboxBackend(Option<String>),
    RestartDeviceWorker,
    PlayerToggleExpand,
    PlayerClose,

    QuitKeepRunning,
    QuitStopAll,
}

type DispatchFn = dyn Fn(AppAction, &mut gpui::App);

/// Cloneable handle passed into views instead of dozens of per-action closures.
#[derive(Clone)]
pub struct Dispatch(Rc<DispatchFn>);

impl Dispatch {
    pub fn new(f: impl Fn(AppAction, &mut gpui::App) + 'static) -> Self {
        Self(Rc::new(f))
    }

    pub fn emit(&self, action: AppAction, app: &mut gpui::App) {
        (self.0)(action, app);
    }

    /// Returns a GPUI click listener that emits a cloned `AppAction`.
    pub fn on_click(
        &self,
        action: AppAction,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static {
        let d = self.clone();
        move |_, _, app| d.emit(action.clone(), app)
    }
}
