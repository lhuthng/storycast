//! Standalone GPUI desktop studio for Storycast.

mod actions;
mod app_config;
mod audio;
mod client;
mod dispatch;
mod entity;
mod icons;
mod launcher;
mod remote_tunnel;
mod render_impl;
mod state;
mod theme;
mod ui;

use actions::UiUpdate;
use app_config::{AppConfig, ExternalEditor, RecentWorkspace, RemoteConductor};
use audio::PlayerController;
use client::{ConductorClient, WorkerClient};
use dispatch::{AppAction, Dispatch};
use entity::{EntityRef, Overlay};
use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Application, Bounds, Context, KeyBinding, Menu,
    MenuItem, Render, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use icons::StorycastAssets;
use launcher::{KeepAwakeGuard, LockStatus};
use remote_tunnel::SshTunnel;
use state::{CenterView, ConnectingState, PackSource, WorkspaceSnapshot};
use std::path::PathBuf;
use std::sync::Arc;

actions!(storycast_app, [Quit]);

struct StorycastApp {
    rt: Arc<tokio::runtime::Runtime>,
    config: AppConfig,
    active_workspace: Option<RecentWorkspace>,
    active_remote: Option<RemoteConductor>,
    remote_client: Option<ConductorClient>,
    remote_tunnel: Option<SshTunnel>,
    remote_known_offline: bool,
    local_browse_offline: bool,
    connecting: Option<ConnectingState>,
    device_worker_pid: Option<u32>,
    device_worker_gen: u64,
    snapshot: WorkspaceSnapshot,
    sse_rx: Option<tokio::sync::mpsc::UnboundedReceiver<bm_protocol::ControlEvent>>,
    ui_tx: tokio::sync::mpsc::UnboundedSender<UiUpdate>,
    ui_rx: tokio::sync::mpsc::UnboundedReceiver<UiUpdate>,
    starting_conductor: Option<(std::process::Child, std::time::Instant)>,
    last_start_poll: Option<std::time::Instant>,
    refresh_epoch: u64,
    snapshot_in_flight: bool,
    snapshot_refresh_pending: bool,
    workspace_cache: std::collections::HashMap<PathBuf, actions::CachedWorkspace>,
    workers_sse_seq: u64,
    local_log_seq: u64,
    view: CenterView,
    inspector_open: bool,
    keep_awake_guard: KeepAwakeGuard,
    selected_entity: Option<EntityRef>,
    selected_character_id: Option<String>,
    cast_loaded: bool,
    cast_loading: bool,
    segments_loading: bool,
    packs_loaded: bool,
    packs_loading: bool,
    scripts_loaded: bool,
    scripts_loading: bool,
    cached_bm_path: Option<PathBuf>,
    cached_preview_bytes: u64,
    pipeline_cache: ui::pipeline::PipelineRowCache,
    collapsed_groups: std::collections::BTreeSet<String>,
    fleet_feed_open: bool,
    fleet_feed_tall: bool,
    fleet_log_filter: state::FleetLogFilter,
    fleet_log_scroll: gpui::ScrollHandle,
    fleet_log_unread: usize,
    overlay: Option<Overlay>,
    needs_modal_focus: bool,
    force_quit: bool,
    fleet_anim: state::FleetAnimState,
    pack_source: PackSource,
    pack_kind_filter: Option<bm_protocol::PackKind>,
    selected_pack: Option<(bm_protocol::PackKind, String)>,
    pack_details: std::collections::HashMap<String, crate::client::PackDetail>,
    pack_detail_loading: Option<String>,
    failed_only: bool,
    add_worker: ui::add_worker::AddWorkerForm,
    remote_form: ui::connect_remote::ConnectRemoteForm,
    ws_form: ui::settings::WorkspaceSettingsForm,
    settings_tab: ui::settings::SettingsTab,
    providers: Vec<crate::client::ProviderInfo>,
    providers_loaded: bool,
    providers_loading: bool,
    provider_form: Option<ui::settings::ProviderForm>,
    provider_models: Option<ui::settings::ProviderModelsPanel>,
    provider_test: Option<(String, crate::client::ProviderTestResult)>,
    provider_delete_error: Option<(String, String)>,
    settings_input: Option<ui::settings::SettingsInput>,
    settings_search_due: Option<std::time::Instant>,
    models_form: ui::settings::ModelsForm,
    model_picker: Option<ui::settings::ModelPickerState>,
    stats: Option<serde_json::Value>,
    stats_loaded: bool,
    stats_loading: bool,
    stats_last_refresh: Option<std::time::Instant>,
    stats_filters: ui::settings::StatsFilters,
    modal_focus: gpui::FocusHandle,
    root_focus: gpui::FocusHandle,
    needs_root_focus: bool,
    tooltips: ui::inspectable::TooltipStack,
    canvas_offset: gpui::Point<gpui::Pixels>,
    pan_last: Option<gpui::Point<gpui::Pixels>>,
    player_expanded: bool,
    player: PlayerController,
}

impl StorycastApp {
    fn new(cx: &mut Context<Self>) -> Self {
        let rt = Arc::new(
            tokio::runtime::Runtime::new().expect("tokio runtime must start for control plane"),
        );
        let config = AppConfig::load_default();
        let device_chatterbox_backend = config.chatterbox_backend.clone();
        let (ui_tx, ui_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut keep_awake_guard = KeepAwakeGuard::new();
        keep_awake_guard.set_enabled(config.keep_awake);
        let mut app = Self {
            rt,
            config,
            active_workspace: None,
            active_remote: None,
            remote_client: None,
            remote_tunnel: None,
            remote_known_offline: false,
            local_browse_offline: false,
            connecting: None,
            device_worker_pid: None,
            device_worker_gen: 0,
            snapshot: WorkspaceSnapshot {
                device_chatterbox_backend,
                ..WorkspaceSnapshot::default()
            },
            sse_rx: None,
            ui_tx,
            ui_rx,
            starting_conductor: None,
            last_start_poll: None,
            refresh_epoch: 0,
            snapshot_in_flight: false,
            snapshot_refresh_pending: false,
            workspace_cache: std::collections::HashMap::new(),
            workers_sse_seq: 0,
            local_log_seq: 0,
            view: CenterView::Fleet,
            inspector_open: false,
            keep_awake_guard,
            selected_entity: None,
            selected_character_id: None,
            cast_loaded: false,
            cast_loading: false,
            segments_loading: false,
            packs_loaded: false,
            packs_loading: false,
            scripts_loaded: false,
            scripts_loading: false,
            cached_bm_path: None,
            cached_preview_bytes: 0,
            pipeline_cache: ui::pipeline::PipelineRowCache::default(),
            collapsed_groups: std::collections::BTreeSet::new(),
            fleet_feed_open: true,
            fleet_feed_tall: false,
            fleet_log_filter: state::FleetLogFilter::All,
            fleet_log_scroll: gpui::ScrollHandle::new(),
            fleet_log_unread: 0,
            overlay: None,
            needs_modal_focus: false,
            force_quit: false,
            fleet_anim: state::FleetAnimState::default(),
            pack_source: PackSource::Local,
            pack_kind_filter: None,
            selected_pack: None,
            pack_details: std::collections::HashMap::new(),
            pack_detail_loading: None,
            failed_only: false,
            add_worker: ui::add_worker::AddWorkerForm::default(),
            remote_form: ui::connect_remote::ConnectRemoteForm::default(),
            ws_form: ui::settings::WorkspaceSettingsForm::default(),
            settings_tab: ui::settings::SettingsTab::General,
            providers: Vec::new(),
            providers_loaded: false,
            providers_loading: false,
            provider_form: None,
            provider_models: None,
            provider_test: None,
            provider_delete_error: None,
            settings_input: None,
            settings_search_due: None,
            models_form: ui::settings::ModelsForm::default(),
            model_picker: None,
            stats: None,
            stats_loaded: false,
            stats_loading: false,
            stats_last_refresh: None,
            stats_filters: ui::settings::StatsFilters::default(),
            modal_focus: cx.focus_handle(),
            root_focus: cx.focus_handle(),
            needs_root_focus: true,
            tooltips: ui::inspectable::TooltipStack::default(),
            canvas_offset: gpui::point(px(0.0), px(0.0)),
            pan_last: None,
            player_expanded: false,
            player: PlayerController::new(),
        };
        app.refresh_local_store_stats();
        app
    }

    pub(crate) fn handle_root_key(&mut self, ev: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let mods = &ev.keystroke.modifiers;
        let typing_in_input = matches!(
            self.overlay,
            Some(Overlay::AddWorker | Overlay::ConnectRemote)
        ) || self.settings_input.is_some()
            || self.ws_form.field.is_some();

        if key == "v"
            && (mods.platform || mods.control)
            && matches!(self.overlay, Some(Overlay::ManualStep(_)))
        {
            self.manual_step_paste_answer(cx);
            return;
        }
        if key == "t"
            && !typing_in_input
            && !mods.control
            && !mods.platform
            && !mods.alt
            && self.tooltips.pin_hovered()
        {
            cx.notify();
            return;
        }
        if key == "escape" {
            if self.tooltips.pop_pinned() {
                cx.notify();
                return;
            }
            if !typing_in_input
                && self.overlay.is_some()
                && !matches!(self.overlay, Some(Overlay::QuitConfirm))
            {
                self.overlay = None;
                self.tooltips.clear();
                cx.notify();
            }
        }
    }

    pub(crate) fn is_fleet_log_at_bottom(&self) -> bool {
        let max_y = f32::from(self.fleet_log_scroll.max_offset().height);
        if max_y <= 4.0 {
            return true;
        }
        let scrolled = -f32::from(self.fleet_log_scroll.offset().y);
        scrolled >= max_y - 24.0
    }

    pub(crate) fn handle_close_request(&mut self, cx: &mut Context<Self>) -> bool {
        if self.force_quit {
            return true;
        }
        let busy = self.snapshot.conductor_online
            || self.starting_conductor.is_some()
            || self
                .snapshot
                .worker_states
                .values()
                .any(|s| *s == state::WorkerVisualState::Provisioning);
        if !busy {
            true
        } else {
            self.overlay = Some(Overlay::QuitConfirm);
            cx.notify();
            false
        }
    }

    fn dispatch_action(&mut self, action: AppAction, cx: &mut Context<Self>) {
        if self.try_dispatch_settings_action(&action, cx) {
            return;
        }
        match action {
            AppAction::OpenWorkspaceDialog => {
                self.overlay = None;
                self.open_workspace_dialog(cx);
            }
            AppAction::SelectRecentWorkspace(path) => {
                if let Some(ws) = self
                    .config
                    .recent_workspaces
                    .iter()
                    .find(|w| w.descriptor_path == path)
                    .cloned()
                {
                    self.select_local_workspace(ws);
                    cx.notify();
                }
            }
            AppAction::StartLocalWorkspace(path) => {
                self.start_local_workspace(path, cx);
            }
            AppAction::BrowseLocalOffline => {
                self.local_browse_offline = true;
                cx.notify();
            }
            AppAction::RemoveRecentWorkspace(path) => {
                self.remove_recent_workspace(path, cx);
            }
            AppAction::RevealWorkspaceDir(path) => {
                let target = self
                    .config
                    .recent_workspaces
                    .iter()
                    .find(|w| w.descriptor_path == path)
                    .map(|w| w.dir.clone())
                    .unwrap_or_else(|| {
                        path.parent().unwrap_or(path.as_path()).to_path_buf()
                    });
                let _ = launcher::reveal_in_finder(&target);
                cx.notify();
            }
            AppAction::CancelConnect => self.cancel_connect(cx),
            AppAction::RefreshFromLock => {
                self.refresh_from_lock();
                self.refresh_local_store_stats();
                cx.notify();
            }
            AppAction::SetView(v) => {
                self.view = v;
                if matches!(self.overlay, Some(Overlay::CommandPalette)) {
                    self.overlay = None;
                }
                match v {
                    CenterView::Cast => self.ensure_cast_loaded(),
                    CenterView::Packs => self.ensure_packs_loaded(),
                    CenterView::Scripts => self.ensure_scripts_loaded(),
                    CenterView::Settings => self.refresh_local_store_stats(),
                    _ => {}
                }
                cx.notify();
            }
            AppAction::ToggleSidebar => {
                self.config.sidebar_open = !self.config.sidebar_open;
                let _ = self.config.save_default();
                cx.notify();
            }
            AppAction::ToggleInspector => {
                self.inspector_open = !self.inspector_open;
                cx.notify();
            }
            AppAction::CloseInspector => {
                self.inspector_open = false;
                cx.notify();
            }
            AppAction::DismissError => {
                self.snapshot.last_error = None;
                cx.notify();
            }
            AppAction::Inspect(target) => {
                self.overlay = None;
                self.selected_entity = Some(target);
                self.inspector_open = true;
                cx.notify();
            }
            AppAction::OpenContextMenu { target, pos } => {
                self.overlay = Some(Overlay::ContextMenu { target, pos });
                cx.notify();
            }
            AppAction::RequestConfirm(spec) => {
                self.overlay = Some(Overlay::Confirm(spec));
                cx.notify();
            }
            AppAction::CloseOverlay => {
                self.overlay = None;
                self.tooltips.clear();
                self.add_worker.open = false;
                self.remote_form.cancel();
                self.needs_root_focus = true;
                cx.notify();
            }
            AppAction::OpenConnectRemote => self.open_connect_remote(cx),
            AppAction::SelectRemoteWorkspace(name) => self.select_remote_workspace(name, cx),
            AppAction::ConnectRemoteNow(name) => self.connect_remote_now(name, cx),
            AppAction::StartRemoteNow(name) => self.start_remote_now(name, cx),
            AppAction::DisconnectRemote(name) => self.disconnect_remote(name, cx),
            AppAction::RemoveRemote(name) => self.remove_remote(name, cx),
            AppAction::OpenCommandPalette => {
                self.overlay = if matches!(self.overlay, Some(Overlay::CommandPalette)) {
                    None
                } else {
                    Some(Overlay::CommandPalette)
                };
                cx.notify();
            }
            AppAction::OpenAddWorker => {
                let is_remote = self.active_remote.is_some();
                let has_local = self.snapshot.workers.iter().any(|w| w.alias == "local");
                self.add_worker.open_default(is_remote, has_local);
                self.overlay = Some(Overlay::AddWorker);
                self.needs_modal_focus = true;
                cx.notify();
            }
            AppAction::StartConductor => self.start_or_refresh_local(cx),
            AppAction::DownloadBm => self.download_bm(cx),
            AppAction::ShutdownConductor { shutdown_workers } => {
                self.shutdown_conductor_action(shutdown_workers, cx);
            }
            AppAction::ResumeRun => self.run_conductor_action("resume", cx),
            AppAction::PauseRun => self.run_conductor_action("pause", cx),
            AppAction::StopRun => self.run_conductor_action("stop", cx),
            AppAction::DismissStale => {
                self.snapshot.stale_ignored = true;
                cx.notify();
            }
            AppAction::ConnectWorker(wid) => self.connect_worker_action(wid, cx),
            AppAction::DisconnectWorker {
                worker_id,
                shutdown,
            } => self.disconnect_worker_action(worker_id, shutdown, cx),
            AppAction::ToggleDrainWorker(wid) => self.worker_direct_action(wid, false, cx),
            AppAction::RecheckWorker(wid) => self.worker_direct_action(wid, true, cx),
            AppAction::InstallWorkerEngine { worker_id, engine } => {
                self.install_worker_engine_action(worker_id, engine, cx)
            }
            AppAction::WakeSavedWorker(alias) => self.wake_saved_worker_by_alias(&alias, cx),
            AppAction::RemoveSavedWorker(alias) => self.remove_saved_worker(alias, cx),
            AppAction::TuneWorker {
                worker_id,
                max_jobs,
                auto_off,
            } => self.update_worker_tuning(worker_id, max_jobs, auto_off, cx),
            AppAction::Chain(ca) => self.apply_chain_action(ca, cx),
            AppAction::ToggleChapterGroup(group) => {
                if !self.collapsed_groups.remove(&group) {
                    self.collapsed_groups.insert(group);
                }
                cx.notify();
            }
            AppAction::ToggleFailedOnly => {
                self.failed_only = !self.failed_only;
                cx.notify();
            }
            AppAction::PlayChapter(ch) => self.play_chapter_audio(ch, cx),
            AppAction::RetryChapter {
                chapter_id,
                ordinal,
            } => self.retry_chapter_action(chapter_id, ordinal, cx),
            AppAction::RedoChapterFrom {
                chapter_id,
                ordinal,
                from_step,
            } => self.redo_chapter_from_action(chapter_id, ordinal, from_step, cx),
            AppAction::RetryAllFailed => self.retry_all_failed_action(cx),
            AppAction::OpenChapterStagesModal {
                chapter_id,
                ordinal,
            } => {
                self.tooltips.clear();
                self.needs_root_focus = true;
                self.open_chapter_stages_modal(chapter_id, ordinal, cx);
            }
            AppAction::OpenManualStepModal {
                chapter_id,
                ordinal,
                step,
            } => self.open_manual_step_modal(chapter_id, ordinal, step, cx),
            AppAction::ManualStepSelectPart(part) => self.manual_step_select_part(part, cx),
            AppAction::ManualStepToggleSingleChunk(single) => {
                self.manual_step_toggle_single_chunk(single, cx)
            }
            AppAction::ManualStepSelectChunk(idx) => self.manual_step_select_chunk(idx, cx),
            AppAction::ManualStepCopyPrompt => self.manual_step_copy_prompt(cx),
            AppAction::ManualStepPasteAnswer => self.manual_step_paste_answer(cx),
            AppAction::ManualStepClearAnswer => self.manual_step_clear_answer(cx),
            AppAction::ManualStepSubmit => self.manual_step_submit(cx),
            AppAction::HoverInspect(entry) => {
                if self.tooltips.hovered != entry {
                    self.tooltips.set_hovered(entry);
                    cx.notify();
                }
            }
            AppAction::ClearHoverInspect(id) => {
                let had = self.tooltips.hovered.is_some();
                self.tooltips.clear_hovered_if(&id);
                if had && self.tooltips.hovered.is_none() {
                    cx.notify();
                }
            }
            AppAction::UnpinInspect(id) => {
                self.tooltips.unpin_id(&id);
                cx.notify();
            }
            AppAction::OpenChapterCompositionModal {
                chapter_id,
                ordinal,
            } => self.open_chapter_composition_modal(chapter_id, ordinal, cx),
            AppAction::RetakeSegment {
                chapter_id,
                line_id,
            } => self.retake_segment_action(chapter_id, line_id, cx),
            AppAction::SelectCharacter(id) => {
                self.load_character_segments(id, cx);
            }
            AppAction::PlaySegmentInScope { scope, segment } => {
                self.play_segment_in_scope(scope, segment, cx);
            }
            AppAction::LoadMoreSegments => self.load_more_segments(cx),
            AppAction::OpenVoiceStudioForCharacter(cid) => {
                self.open_voice_studio_for_character(cid, cx);
            }
            AppAction::OpenVoiceStudioForSegment(seg) => {
                self.open_voice_studio_for_segment(*seg, cx);
            }
            AppAction::VoiceStudioSelectPack(pack) => {
                if let Some(Overlay::VoiceStudio(m)) = self.overlay.as_mut() {
                    m.selected_pack = Some(pack);
                    cx.notify();
                }
            }
            AppAction::VoiceStudioSelectVoice(voice) => {
                if let Some(Overlay::VoiceStudio(m)) = self.overlay.as_mut() {
                    m.selected_voice = Some(voice);
                    m.impact = None;
                    m.loading_impact = false;
                    cx.notify();
                }
            }
            AppAction::VoiceStudioPlayOriginal => self.voice_studio_play_original(cx),
            AppAction::VoiceStudioTrySelected => self.voice_studio_try_selected(cx),
            AppAction::VoiceStudioPreviewImpact => self.voice_studio_preview_impact(cx),
            AppAction::ApplyVoiceReplace {
                character_id,
                voice,
            } => self.apply_voice_replace(character_id, voice, cx),
            AppAction::OpenCastMergeModal(from_id) => self.open_cast_merge_modal(from_id, cx),
            AppAction::CastMergeSelectTarget(into) => {
                if let Some(Overlay::CastMerge(m)) = self.overlay.as_mut() {
                    m.selected_into = Some(into);
                    m.impact = None;
                    m.loading_impact = false;
                    cx.notify();
                }
            }
            AppAction::CastMergePreviewImpact => self.cast_merge_preview_impact(cx),
            AppAction::ApplyCharacterMerge { from, into } => {
                self.apply_character_merge(from, into, cx);
            }
            AppAction::ToggleFleetLog => {
                self.fleet_feed_open = !self.fleet_feed_open;
                cx.notify();
            }
            AppAction::ToggleFleetLogTall => {
                self.fleet_feed_tall = !self.fleet_feed_tall;
                cx.notify();
            }
            AppAction::SetFleetLogFilter(flt) => {
                self.fleet_log_filter = flt;
                cx.notify();
            }
            AppAction::ScrollFleetLogBottom => {
                self.fleet_log_scroll.scroll_to_bottom();
                self.fleet_log_unread = 0;
                cx.notify();
            }
            AppAction::OpenScriptsInEditor => self.open_scripts_in_editor(cx),
            AppAction::OpenFileInEditor(path) => self.open_file_in_editor(&path, cx),
            AppAction::SetPackSource(src) => {
                self.pack_source = src;
                self.selected_pack = None;
                self.pack_detail_loading = None;
                if src == PackSource::LiveR2 && self.snapshot.live_packs.is_empty() {
                    self.fetch_live_packs(cx);
                } else {
                    cx.notify();
                }
            }
            AppAction::SetPackKindFilter(kind) => {
                self.pack_kind_filter = kind;
                cx.notify();
            }
            AppAction::SelectPack { kind, id, version } => {
                self.select_pack_action(kind, id, version, cx);
            }
            AppAction::PlayPackAudio {
                pack_key,
                file_path,
            } => {
                self.play_pack_audio(pack_key, file_path, cx);
            }
            AppAction::FetchLivePacks => {
                self.pack_details.clear();
                self.fetch_live_packs(cx);
            }
            AppAction::PreflightInstallPack { kind, id } => {
                self.install_pack_action(kind, id, cx);
            }
            AppAction::PreflightRemoveSetting { setting, value } => {
                self.remove_setting_action(setting, value, cx);
            }
            AppAction::CycleEditor => {
                self.config.editor = match self.config.editor {
                    ExternalEditor::Zed => ExternalEditor::VsCode,
                    ExternalEditor::VsCode => ExternalEditor::Zed,
                    ExternalEditor::Custom(_) => ExternalEditor::Zed,
                };
                let _ = self.config.save_default();
                cx.notify();
            }
            AppAction::ToggleKeepAwake => {
                self.config.keep_awake = !self.config.keep_awake;
                self.keep_awake_guard.set_enabled(self.config.keep_awake);
                let _ = self.config.save_default();
                cx.notify();
            }
            AppAction::PlayerToggle => {
                self.player.toggle_play();
                cx.notify();
            }
            AppAction::PlayerPrev => self.step_player_queue(-1, cx),
            AppAction::PlayerNext => self.step_player_queue(1, cx),
            AppAction::PlayerSeekRatio(ratio) => {
                self.player.seek_to_ratio(ratio);
                cx.notify();
            }
            AppAction::PlayerCycleSpeed => {
                self.player.cycle_speed();
                cx.notify();
            }
            AppAction::PlayerToggleAutoPlay => {
                self.player.toggle_auto_play();
                cx.notify();
            }
            AppAction::PlayerToggleLiveScore => {
                let live = self.player.toggle_live_score();
                if let Some(ch_id) = self
                    .player
                    .snapshot()
                    .active_key
                    .as_deref()
                    .and_then(|k| k.strip_prefix("chapter:"))
                    .map(str::to_owned)
                {
                    if let Some(ch) = self
                        .snapshot
                        .chapters
                        .iter()
                        .find(|c| c.id == ch_id)
                        .cloned()
                    {
                        self.player.stop();
                        self.play_chapter_audio(ch, cx);
                    }
                }
                self.set_status(
                    crate::actions::StatusTone::Info,
                    if live {
                        "Player mode: Live .sco streaming"
                    } else {
                        "Player mode: Bounced chapter audio"
                    },
                );
                cx.notify();
            }
            AppAction::SetDeviceChatterboxBackend(backend) => {
                let label = match backend.as_deref() {
                    Some("mlx") => "MLX (fp16)",
                    Some("onnx-fp16") => "ONNX fp16",
                    Some("onnx") => "ONNX q4",
                    Some(other) => other,
                    None => "Auto",
                }
                .to_owned();
                self.config.chatterbox_backend = backend.clone();
                self.snapshot.device_chatterbox_backend = backend;
                let _ = self
                    .config
                    .save_to(&crate::app_config::AppConfig::config_path(&self.config.store_dir));
                if self.device_worker_pid.is_some() {
                    self.overlay = Some(Overlay::Confirm(Box::new(
                        ui::modal::ConfirmModalSpec {
                            title: "Restart local worker now?".to_owned(),
                            message: format!(
                                "Switched this device's Chatterbox backend to {label}. Restart now to apply it, or cancel to restart later."
                            ),
                            detail: None,
                            confirm_label: "Restart now".to_owned(),
                            tone: crate::entity::Tone::Warn,
                            action: Box::new(AppAction::RestartDeviceWorker),
                        },
                    )));
                } else {
                    self.set_status(
                        crate::actions::StatusTone::Info,
                        format!("Local backend set to {label}."),
                    );
                }
                cx.notify();
            }
            AppAction::RestartDeviceWorker => {
                self.overlay = None;
                self.start_device_worker(cx);
            }
            AppAction::PlayerToggleExpand => {
                self.player_expanded = !self.player_expanded;
                cx.notify();
            }
            AppAction::PlayerClose => {
                self.player_expanded = false;
                self.player.clear();
                cx.notify();
            }
            AppAction::QuitKeepRunning => {
                self.force_quit = true;
                cx.quit();
            }
            AppAction::QuitStopAll => {
                self.force_quit = true;
                self.stop_device_worker();
                self.stop_ssh_workers();
                if let Some(ws) = &self.active_workspace {
                    if let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) {
                        if let Ok(client) = ConductorClient::from_lock(&lock) {
                            let _ = self.rt.block_on(async move {
                                tokio::time::timeout(
                                    std::time::Duration::from_secs(2),
                                    client.shutdown_conductor(true),
                                )
                                .await
                            });
                        }
                    }
                }
                cx.quit();
            }
            _ => {}
        }
    }

    fn make_dispatch(&self, cx: &Context<Self>) -> Dispatch {
        let weak = cx.entity().downgrade();
        Dispatch::new(move |action, app| {
            let _ = weak.update(app, |this, cx| this.dispatch_action(action, cx));
        })
    }
}

fn main() {
    Application::new()
        .with_assets(StorycastAssets)
        .run(|cx: &mut App| {
            cx.activate(true);
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.set_menus(vec![Menu {
                name: "Storycast".into(),
                items: vec![MenuItem::action("Quit Storycast", Quit)],
            }]);
            let bounds = Bounds::centered(None, gpui::size(px(1280.0), px(800.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Storycast".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let app_weak_slot: Arc<std::sync::Mutex<Option<gpui::WeakEntity<StorycastApp>>>> =
                Arc::new(std::sync::Mutex::new(None));
            let quit_slot = Arc::clone(&app_weak_slot);
            cx.on_action(move |_: &Quit, cx| {
                let weak = quit_slot.lock().ok().and_then(|g| g.clone());
                if let Some(weak) = weak {
                    let should_quit = weak
                        .update(cx, |this, cx| this.handle_close_request(cx))
                        .unwrap_or(true);
                    if should_quit {
                        cx.quit();
                    }
                } else {
                    cx.quit();
                }
            });
            let _ = cx.open_window(options, |window, cx| {
                let entity = cx.new(StorycastApp::new);
                let weak = entity.downgrade();
                let weak_close = entity.downgrade();
                window.on_window_should_close(cx, move |_window, cx| {
                    weak_close
                        .update(cx, |this, cx| this.handle_close_request(cx))
                        .unwrap_or(true)
                });
                if let Ok(mut slot) = app_weak_slot.lock() {
                    *slot = Some(weak.clone());
                }
                cx.spawn(async move |cx| {
                    let mut fast_mode = false;
                    loop {
                        // High-rate tick ONLY during brief transient Fleet animations on the Fleet tab.
                        let delay_ms = if fast_mode { 20 } else { 150 };
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(delay_ms))
                            .await;
                        let res = weak.update(cx, |this, cx| {
                            let a = this.poll_starting_conductor();
                            let b = this.drain_sse_events();
                            let c = this.drain_ui_updates();
                            let pt = this.player.tick();
                            if pt.ended
                                && this.player.snapshot().auto_play
                                && this.player.snapshot().has_next
                            {
                                this.step_player_queue(1, cx);
                            }
                            let searching = this.poll_settings_search(cx);
                            let on_fleet = this.view == CenterView::Fleet;
                            let animating = on_fleet
                                && this
                                    .fleet_anim
                                    .tick(&this.snapshot, this.starting_conductor.is_some());
                            if a || b || c || pt.changed || animating || searching {
                                cx.notify();
                            }
                            animating
                        });
                        match res {
                            Ok(active) => fast_mode = active,
                            Err(_) => break,
                        }
                    }
                })
                .detach();
                entity
            });
        });
}
