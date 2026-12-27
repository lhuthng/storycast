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
mod state;
mod theme;
mod ui;

use actions::{PendingCastOp, UiUpdate};
use app_config::{AppConfig, ExternalEditor, RecentWorkspace, RemoteConductor};
use audio::PlayerController;
use client::{ConductorClient, WorkerClient};
use dispatch::{AppAction, Dispatch};
use entity::{EntityRef, Overlay};
use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Application, Bounds, Context, KeyBinding, Menu,
    MenuItem, Render, Window, WindowBounds, WindowOptions,
};
use icons::StorycastAssets;
use launcher::{KeepAwakeGuard, LockStatus};
use remote_tunnel::SshTunnel;
use state::{CenterView, PackSource, WorkspaceSnapshot};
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
    snapshot: WorkspaceSnapshot,
    sse_rx: Option<tokio::sync::mpsc::UnboundedReceiver<bm_protocol::ControlEvent>>,
    ui_tx: tokio::sync::mpsc::UnboundedSender<UiUpdate>,
    ui_rx: tokio::sync::mpsc::UnboundedReceiver<UiUpdate>,
    starting_conductor: Option<(std::process::Child, std::time::Instant)>,
    last_start_poll: Option<std::time::Instant>,
    refresh_epoch: u64,
    snapshot_in_flight: bool,
    workspace_loading: bool,
    loading_step: Option<String>,
    workspace_cache: std::collections::HashMap<PathBuf, actions::CachedWorkspace>,
    workers_sse_seq: u64,
    local_log_seq: u64,
    pending_cast_op: Option<PendingCastOp>,
    view: CenterView,
    inspector_open: bool,
    keep_awake_guard: KeepAwakeGuard,
    selected_entity: Option<EntityRef>,
    selected_character_id: Option<String>,
    cast_picker: Option<state::CastPicker>,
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
    failed_only: bool,
    add_worker: ui::add_worker::AddWorkerForm,
    remote_form: ui::connect_remote::ConnectRemoteForm,
    ws_form: ui::settings::WorkspaceSettingsForm,
    modal_focus: gpui::FocusHandle,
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
        let (ui_tx, ui_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut keep_awake_guard = KeepAwakeGuard::new();
        keep_awake_guard.set_enabled(config.keep_awake);
        Self {
            rt,
            config,
            active_workspace: None,
            active_remote: None,
            remote_client: None,
            remote_tunnel: None,
            snapshot: WorkspaceSnapshot::default(),
            sse_rx: None,
            ui_tx,
            ui_rx,
            starting_conductor: None,
            last_start_poll: None,
            refresh_epoch: 0,
            snapshot_in_flight: false,
            workspace_loading: false,
            loading_step: None,
            workspace_cache: std::collections::HashMap::new(),
            workers_sse_seq: 0,
            local_log_seq: 0,
            pending_cast_op: None,
            view: CenterView::Fleet,
            inspector_open: false,
            keep_awake_guard,
            selected_entity: None,
            selected_character_id: None,
            cast_picker: None,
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
            failed_only: false,
            add_worker: ui::add_worker::AddWorkerForm::default(),
            remote_form: ui::connect_remote::ConnectRemoteForm::default(),
            ws_form: ui::settings::WorkspaceSettingsForm::default(),
            modal_focus: cx.focus_handle(),
            canvas_offset: gpui::point(px(0.0), px(0.0)),
            pan_last: None,
            player_expanded: false,
            player: PlayerController::new(),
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
                    self.activate_workspace(ws);
                    cx.notify();
                }
            }
            AppAction::RefreshFromLock => {
                self.refresh_from_lock();
                cx.notify();
            }
            AppAction::SetView(v) => {
                self.view = v;
                if matches!(self.overlay, Some(Overlay::CommandPalette)) {
                    self.overlay = None;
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
            AppAction::CloseOverlay => {
                self.overlay = None;
                self.add_worker.open = false;
                self.remote_form.cancel();
                cx.notify();
            }
            AppAction::OpenConnectRemote => self.open_connect_remote(cx),
            AppAction::ActivateRemote(name) => self.activate_remote(name, cx),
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
            AppAction::RetryAllFailed => self.retry_all_failed_action(cx),
            AppAction::SelectCharacter(id) => {
                self.cast_picker = None;
                self.load_character_segments(id, cx);
            }
            AppAction::PlaySegment(seg) => self.play_segment(seg, cx),
            AppAction::LoadMoreSegments => self.load_more_segments(cx),
            AppAction::SetCastPicker(picker) => {
                self.cast_picker = picker;
                cx.notify();
            }
            AppAction::PreviewVoiceReplace {
                character_id,
                voice,
            } => self.preview_voice_replace(character_id, voice, cx),
            AppAction::PreviewCharacterMerge { from, into } => {
                self.preview_character_merge(from, into, cx);
            }
            AppAction::ConfirmCastImpact => self.confirm_cast_impact(cx),
            AppAction::DismissCastImpact => {
                self.pending_cast_op = None;
                self.snapshot.pending_impact = None;
                cx.notify();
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
            AppAction::SetPackSource(src) => {
                self.pack_source = src;
                cx.notify();
            }
            AppAction::FetchLivePacks => self.fetch_live_packs(cx),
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
            AppAction::PlayerSeekDelta(secs) => {
                self.player.seek_by_secs(secs);
                cx.notify();
            }
            AppAction::PlayerSeekRatio(ratio) => {
                self.player.seek_to_ratio(ratio);
                cx.notify();
            }
            AppAction::PlayerCycleSpeed => {
                self.player.cycle_speed();
                cx.notify();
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
                if let Some(ws) = &self.active_workspace {
                    if let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) {
                        if let Ok(client) = ConductorClient::from_lock(&lock) {
                            self.rt.block_on(async move {
                                let _ = client.shutdown_conductor(true).await;
                            });
                        }
                    }
                }
                cx.quit();
            }
        }
    }

    fn make_dispatch(&self, cx: &Context<Self>) -> Dispatch {
        let weak = cx.entity().downgrade();
        Dispatch::new(move |action, app| {
            let _ = weak.update(app, |this, cx| this.dispatch_action(action, cx));
        })
    }
}

impl Render for StorycastApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_sse_events();
        if self.needs_modal_focus {
            self.needs_modal_focus = false;
            self.modal_focus.focus(window);
        }
        let dispatch = self.make_dispatch(cx);
        let ws_name = self
            .active_workspace
            .as_ref()
            .map(|w| w.title.clone())
            .or_else(|| {
                self.active_remote
                    .as_ref()
                    .map(|r| format!("Remote · {}", r.name))
            });
        let registry_url = self.config.resolved_config().registry_url;

        let selected_chapter_ordinal = match &self.selected_entity {
            Some(EntityRef::Chapter(ord)) => Some(*ord),
            _ => None,
        };

        let center: AnyElement = match self.view {
            CenterView::Fleet => ui::fleet::render_fleet(
                ws_name.as_deref(),
                if self.workspace_loading {
                    self.loading_step.as_deref().or(Some("Loading workspace…"))
                } else {
                    None
                },
                self.starting_conductor.is_some(),
                &self.snapshot,
                &self.fleet_anim,
                self.selected_entity.as_ref(),
                self.canvas_offset,
                self.fleet_feed_open,
                self.fleet_feed_tall,
                self.fleet_log_filter,
                &self.fleet_log_scroll,
                self.fleet_log_unread,
                self.is_fleet_log_at_bottom(),
                &dispatch,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, _| {
                    if this.overlay.is_none() {
                        this.pan_last = Some(ev.position);
                    }
                }),
                cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                    if this.overlay.is_some() {
                        this.pan_last = None;
                        return;
                    }
                    if let Some(prev) = this.pan_last {
                        this.canvas_offset.x += ev.position.x - prev.x;
                        this.canvas_offset.y += ev.position.y - prev.y;
                        this.pan_last = Some(ev.position);
                        cx.notify();
                    }
                }),
                cx.listener(|this, _, _, _| {
                    this.pan_last = None;
                }),
            ),
            CenterView::Pipeline => ui::pipeline::render_pipeline(
                &self.snapshot,
                selected_chapter_ordinal,
                &self.collapsed_groups,
                self.failed_only,
                &dispatch,
            ),
            CenterView::Cast => {
                let d_sel = dispatch.clone();
                let d_play = dispatch.clone();
                let d_pick = dispatch.clone();
                let d_voice = dispatch.clone();
                let d_merge = dispatch.clone();
                ui::cast::render_cast(
                    &self.snapshot,
                    self.selected_character_id.as_deref(),
                    self.cast_picker.as_ref(),
                    &dispatch,
                    move |id, app| d_sel.emit(AppAction::SelectCharacter(id), app),
                    move |seg, app| d_play.emit(AppAction::PlaySegment(seg), app),
                    dispatch.on_click(AppAction::LoadMoreSegments),
                    move |p, app| d_pick.emit(AppAction::SetCastPicker(p), app),
                    move |cid, voice, app| {
                        d_voice.emit(AppAction::PreviewVoiceReplace { character_id: cid, voice }, app);
                    },
                    move |from, into, app| {
                        d_merge.emit(AppAction::PreviewCharacterMerge { from, into }, app);
                    },
                    dispatch.on_click(AppAction::ConfirmCastImpact),
                    dispatch.on_click(AppAction::DismissCastImpact),
                )
            }
            CenterView::Scripts => ui::scripts::render_scripts(
                &self.snapshot.scripts,
                &self.config.editor,
                dispatch.on_click(AppAction::OpenScriptsInEditor),
            ),
            CenterView::Packs => {
                let d_src = dispatch.clone();
                ui::packs::render_packs(
                    &registry_url,
                    self.pack_source,
                    &self.snapshot.packs,
                    &self.snapshot.live_packs,
                    move |src, app| d_src.emit(AppAction::SetPackSource(src), app),
                    dispatch.on_click(AppAction::FetchLivePacks),
                )
            }
            CenterView::Settings => {
                let entity_field = cx.entity().downgrade();
                ui::settings::render_settings(
                &self.config,
                &self.ws_form,
                self.active_workspace.is_some() || self.remote_client.is_some(),
                self.snapshot.conductor_online,
                &self.modal_focus,
                move |field, window, app| {
                    let _ = entity_field.update(app, |this, cx| {
                        this.focus_workspace_field(field, window, cx);
                    });
                },
                cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    this.handle_workspace_settings_key(ev, cx);
                }),
                cx.listener(|this, _, _, cx| this.save_workspace_settings(cx)),
                dispatch.on_click(AppAction::CycleEditor),
                dispatch.on_click(AppAction::ToggleKeepAwake),
                cx.listener(|this, _, _, cx| {
                    if let Some(dir) = launcher::pick_store_folder() {
                        this.config.store_dir = dir;
                        let _ = this.config.save_default();
                        this.refresh_from_lock();
                        cx.notify();
                    }
                }),
                cx.listener(|this, _, _, cx| {
                    let _ = launcher::reveal_in_finder(&this.config.store_dir);
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| this.clear_preview_cache(cx)),
            )
            }
        };

        let mut center_slot = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col();

        if let Some(err) = self.snapshot.last_error.clone() {
            center_slot = center_slot.child(ui::widgets::error_banner(err, &dispatch));
        }
        center_slot = center_slot.child(center);

        if self.player.snapshot().title != "Nothing playing" {
            let d_seek = dispatch.clone();
            center_slot = center_slot.child(
                div()
                    .absolute()
                    .bottom(px(16.0))
                    .left(px(16.0))
                    .right(px(16.0))
                    .flex()
                    .justify_center()
                    .child(ui::player::render_player_bar(
                        self.player.snapshot(),
                        self.player_expanded,
                        dispatch.on_click(AppAction::PlayerToggle),
                        dispatch.on_click(AppAction::PlayerSeekDelta(-5)),
                        dispatch.on_click(AppAction::PlayerSeekDelta(5)),
                        move |ratio, app| d_seek.emit(AppAction::PlayerSeekRatio(ratio), app),
                        dispatch.on_click(AppAction::PlayerCycleSpeed),
                        dispatch.on_click(AppAction::PlayerToggleExpand),
                        dispatch.on_click(AppAction::PlayerClose),
                    )),
            );
        }

        let mut middle = div().flex_1().w_full().flex().overflow_hidden();
        if self.config.sidebar_open {
            middle = middle.child(ui::chrome::render_sidebar(
                &self.config,
                self.active_workspace.as_ref(),
                self.active_remote.as_ref().map(|r| r.name.as_str()),
                &self.snapshot,
                self.view,
                &dispatch,
            ));
        }
        middle = middle.child(center_slot);
        if self.inspector_open {
            middle = middle.child(ui::inspector::render_inspector(
                &self.snapshot,
                self.selected_entity.as_ref(),
                self.starting_conductor.is_some(),
                &dispatch,
            ));
        }

        let mut root = div()
            .relative()
            .size_full()
            .bg(theme::bg_base())
            .text_color(theme::text_primary())
            .flex()
            .flex_col()
            .child(ui::chrome::render_top_bar(
                self.active_workspace.as_ref(),
                self.active_remote.as_ref().map(|r| r.name.as_str()),
                &self.snapshot,
                self.view,
                self.config.sidebar_open,
                self.inspector_open,
                &dispatch,
            ))
            .child(middle);

        match &self.overlay {
            Some(Overlay::CommandPalette) => {
                root = root.child(ui::overlays::render_command_palette(&dispatch));
            }
            Some(Overlay::ContextMenu { target, pos }) => {
                root = root.child(ui::overlays::render_context_menu(
                    target,
                    *pos,
                    &self.snapshot,
                    &dispatch,
                ));
            }
            Some(Overlay::QuitConfirm) => {
                root = root.child(ui::overlays::render_quit_modal(&self.snapshot, &dispatch));
            }
            Some(Overlay::AddWorker) => {
                let fleet_addr = self
                    .snapshot
                    .join_info
                    .as_ref()
                    .map(|j| j.fleet_addr.clone())
                    .unwrap_or_else(|| "Conductor offline".to_owned());
                let is_remote = self.active_remote.is_some();
                let entity_tab = cx.entity().downgrade();
                let entity_field = cx.entity().downgrade();
                root = root.child(ui::add_worker::render_add_worker_modal(
                    &self.add_worker,
                    &self.modal_focus,
                    is_remote,
                    &fleet_addr,
                    move |tab, app| {
                        let _ = entity_tab.update(app, |this, cx| {
                            this.add_worker.tab = tab;
                            cx.notify();
                        });
                    },
                    move |field, app| {
                        let _ = entity_field.update(app, |this, cx| {
                            this.add_worker.field = field;
                            this.add_worker.selected_all = false;
                            cx.notify();
                        });
                    },
                    cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                        this.handle_add_worker_key(ev, cx);
                    }),
                    cx.listener(|this, _, window, cx| {
                        if let Some(path) = launcher::pick_ssh_key_file() {
                            this.add_worker.key_path = path;
                            this.add_worker.test_state = None;
                        }
                        this.modal_focus.focus(window);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| this.check_ssh_form(cx)),
                    cx.listener(|this, _, _, cx| this.submit_ssh_form(cx)),
                    cx.listener(|this, _, _, cx| this.add_local_worker(cx)),
                    cx.listener(|this, _, _, cx| this.start_device_worker(cx)),
                    cx.listener(|this, _, _, cx| this.copy_join_command(cx)),
                    dispatch.on_click(AppAction::CloseOverlay),
                ));
            }
            Some(Overlay::ConnectRemote) => {
                let entity_mode = cx.entity().downgrade();
                let entity_field = cx.entity().downgrade();
                let entity_ws = cx.entity().downgrade();
                root = root.child(ui::connect_remote::render_connect_remote(
                    &self.remote_form,
                    &self.modal_focus,
                    move |mode, app| {
                        let _ = entity_mode.update(app, |this, cx| this.set_remote_mode(mode, cx));
                    },
                    move |field, app| {
                        let _ =
                            entity_field.update(app, |this, cx| this.set_remote_field(field, cx));
                    },
                    cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                        this.handle_connect_remote_key(ev, cx);
                    }),
                    cx.listener(|this, _, window, cx| {
                        this.pick_remote_ssh_key(cx);
                        this.modal_focus.focus(window);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| this.find_remote_workspaces(cx)),
                    move |dir, app| {
                        let _ = entity_ws
                            .update(app, |this, cx| this.select_remote_workspace(dir, cx));
                    },
                    cx.listener(|this, _, _, cx| this.submit_connect_remote(cx)),
                    cx.listener(|this, _, _, cx| this.close_connect_remote(cx)),
                ));
            }
            None => {}
        }

        root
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
                        let delay_ms = if fast_mode { 16 } else { 150 };
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(delay_ms))
                            .await;
                        let res = weak.update(cx, |this, cx| {
                            let a = this.poll_starting_conductor();
                            let b = this.drain_sse_events();
                            let c = this.drain_ui_updates();
                            let playing_tick = this.player.tick();
                            let animating = this
                                .fleet_anim
                                .tick(&this.snapshot, this.starting_conductor.is_some());
                            if a || b || c || playing_tick || animating {
                                cx.notify();
                            }
                            animating || this.player.snapshot().playing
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
