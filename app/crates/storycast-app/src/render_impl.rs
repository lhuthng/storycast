//! Render implementation for StorycastApp.

use super::*;

impl Render for StorycastApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_sse_events();
        if self.needs_modal_focus {
            self.needs_modal_focus = false;
            self.modal_focus.focus(window);
        }
        if matches!(self.view, CenterView::Settings) {
            match self.settings_tab {
                ui::settings::SettingsTab::Providers | ui::settings::SettingsTab::Models
                    if !self.providers_loaded
                        && !self.providers_loading
                        && (self.snapshot.conductor_online || self.remote_client.is_some()) =>
                {
                    self.load_providers(cx);
                }
                ui::settings::SettingsTab::Stats
                    if !self.stats_loaded
                        && !self.stats_loading
                        && (self.snapshot.conductor_online || self.remote_client.is_some())
                        && self
                            .stats_last_refresh
                            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2)) =>
                {
                    self.refresh_stats(cx);
                }
                _ => {}
            }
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
                let d_pick = dispatch.clone();
                let d_voice = dispatch.clone();
                let d_merge = dispatch.clone();
                ui::cast::render_cast(
                    &self.snapshot,
                    self.selected_character_id.as_deref(),
                    self.cast_picker.as_ref(),
                    &dispatch,
                    move |id, app| d_sel.emit(AppAction::SelectCharacter(id), app),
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
                let props = ui::settings::SettingsProps {
                    cfg: &self.config,
                    ws_form: &self.ws_form,
                    tab: self.settings_tab,
                    providers: &self.providers,
                    providers_loaded: self.providers_loaded,
                    providers_loading: self.providers_loading,
                    provider_form: self.provider_form.as_ref(),
                    provider_models: self.provider_models.as_ref(),
                    provider_test: self.provider_test.as_ref(),
                    provider_delete_error: self.provider_delete_error.as_ref(),
                    settings_input: self.settings_input,
                    models_form: &self.models_form,
                    model_picker: self.model_picker.as_ref(),
                    stats: self.stats.as_ref(),
                    stats_loading: self.stats_loading,
                    stats_filters: &self.stats_filters,
                    has_workspace: self.active_workspace.is_some()
                        || self.remote_client.is_some(),
                    ws_online: self.snapshot.conductor_online,
                    focus: &self.modal_focus,
                    dispatch: dispatch.clone(),
                };
                ui::settings::render_settings(
                    props,
                    cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                        this.handle_settings_key(ev, cx);
                    }),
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
