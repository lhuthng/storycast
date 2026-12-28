//! Central UI command bus (`AppAction`) and cloneable `Dispatch` handle.

use crate::client::{ChapterSummary, SegmentItem};
use crate::entity::EntityRef;
use crate::state::{CastPicker, CenterView, FleetLogFilter, PackSource};
use crate::ui::inspector::ChainAction;
use crate::ui::settings::{
    ModelPickerTarget, ProviderField, SettingsTab, StatsFilterField, WorkspaceField,
};
use bm_protocol::AutoOffPolicy;
use gpui::{ClickEvent, Point, Pixels, Window};
use std::rc::Rc;

/// Every user-initiated action emitted by views, menus, toolbars, and shortcuts.
#[derive(Debug, Clone)]
pub enum AppAction {
    // Workspace & navigation
    OpenWorkspaceDialog,
    SelectRecentWorkspace(std::path::PathBuf),
    RefreshFromLock,
    SetView(CenterView),
    ToggleSidebar,
    ToggleInspector,
    CloseInspector,
    DismissError,

    // Entity selection & context menu
    Inspect(EntityRef),
    OpenContextMenu {
        target: EntityRef,
        pos: Point<Pixels>,
    },
    CloseOverlay,
    OpenCommandPalette,
    OpenAddWorker,

    // Remote conductors
    OpenConnectRemote,
    ActivateRemote(String),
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

    // Chapters
    ToggleChapterGroup(String),
    ToggleFailedOnly,
    PlayChapter(ChapterSummary),
    RetryChapter { chapter_id: String, ordinal: usize },
    RetryAllFailed,

    // Cast Studio
    SelectCharacter(String),
    PlaySegment(SegmentItem),
    AuditionSegment {
        voice: String,
        chapter_id: String,
        line_id: String,
        text: String,
    },
    LoadMoreSegments,
    SetCastPicker(Option<CastPicker>),
    PreviewVoiceReplace { character_id: String, voice: String },
    PreviewCharacterMerge { from: String, into: String },
    ConfirmCastImpact,
    DismissCastImpact,

    // Fleet log & inspector log
    ToggleFleetLog,
    ToggleFleetLogTall,
    SetFleetLogFilter(FleetLogFilter),
    ScrollFleetLogBottom,

    // Scripts, packs, settings, player, quit
    OpenScriptsInEditor,
    SetPackSource(PackSource),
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

    PlayerToggle,
    PlayerSeekDelta(i64),
    PlayerSeekRatio(f64),
    PlayerCycleSpeed,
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
