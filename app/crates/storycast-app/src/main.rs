//! Storycast standalone GPUI desktop studio.

pub(crate) mod actions;
pub(crate) mod app_config;
pub(crate) mod audio;
pub(crate) mod client;
pub(crate) mod icons;
pub(crate) mod launcher;
pub(crate) mod state;
pub(crate) mod theme;
pub(crate) mod ui;

use actions::PendingCastOp;
use app_config::{AppConfig, ExternalEditor, RecentWorkspace};
use audio::PlayerController;
use bm_protocol::ControlEvent;
use client::{InductorClient, WorkerClient};
use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Application, Bounds, Context, KeyBinding, Menu,
    MenuItem, Window, WindowBounds, WindowOptions,
};
use icons::{icon_colored, StorycastAssets};

actions!(storycast, [Quit]);
use launcher::{KeepAwakeGuard, LockStatus};
use state::{CenterView, InspectorTab, LogFilterLevel, PackSource, WorkspaceSnapshot};
use std::path::PathBuf;
use std::sync::Arc;
use ui::widgets::{badge, section_title, status_dot};

struct StorycastApp {
    rt: Arc<tokio::runtime::Runtime>,
    config: AppConfig,
    active_workspace: Option<RecentWorkspace>,
    snapshot: WorkspaceSnapshot,
    sse_rx: Option<tokio::sync::mpsc::UnboundedReceiver<ControlEvent>>,
    starting_inductor: Option<(std::process::Child, std::time::Instant)>,
    pending_cast_op: Option<PendingCastOp>,
    view: CenterView,
    inspector_tab: InspectorTab,
    log_filter: LogFilterLevel,
    inspector_open: bool,
    keep_awake_guard: KeepAwakeGuard,
    selected_worker_id: Option<String>,
    selected_character_id: Option<String>,
    pack_source: PackSource,
    failed_only: bool,
    palette_open: bool,
    status_message: Option<String>,
    player: PlayerController,
}

impl StorycastApp {
    fn new() -> Self {
        let rt = Arc::new(
            tokio::runtime::Runtime::new().expect("tokio runtime must start for control plane"),
        );
        let config = AppConfig::load_default();
        let active_workspace = config.recent_workspaces.first().cloned();
        let mut keep_awake_guard = KeepAwakeGuard::new();
        keep_awake_guard.set_enabled(config.keep_awake);
        let mut app = Self {
            rt,
            config,
            active_workspace,
            snapshot: WorkspaceSnapshot::default(),
            sse_rx: None,
            starting_inductor: None,
            pending_cast_op: None,
            view: CenterView::Fleet,
            inspector_tab: InspectorTab::Inductor,
            log_filter: LogFilterLevel::All,
            inspector_open: false,
            keep_awake_guard,
            selected_worker_id: None,
            selected_character_id: None,
            pack_source: PackSource::Local,
            failed_only: false,
            palette_open: false,
            status_message: None,
            player: PlayerController::new(),
        };
        app.refresh_from_lock();
        app
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let ws_label = self
            .active_workspace
            .as_ref()
            .map(|w| w.title.clone())
            .unwrap_or_else(|| "No Workspace".to_owned());
        let status_color = if self.snapshot.is_running() {
            theme::status_ok()
        } else if self.snapshot.inductor_online {
            theme::status_warn()
        } else {
            theme::status_idle()
        };

        let switcher_views = [
            (CenterView::Fleet, "network"),
            (CenterView::Pipeline, "activity"),
            (CenterView::Cast, "users"),
            (CenterView::Scripts, "code"),
        ];
        let mut switcher = div()
            .p(px(2.0))
            .rounded(px(7.0))
            .bg(theme::bg_surface())
            .border_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .gap(px(2.0));
        for (v, ico) in switcher_views {
            let active = self.view == v;
            switcher = switcher.child(
                div()
                    .id(gpui::SharedString::from(format!("nav-{}", v.label())))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(if active {
                        theme::bg_elevated()
                    } else {
                        theme::bg_surface()
                    })
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .text_color(if active {
                        theme::text_primary()
                    } else {
                        theme::text_muted()
                    })
                    .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view = v;
                        cx.notify();
                    }))
                    .child(icon_colored(
                        ico,
                        13.0,
                        if active {
                            theme::text_primary()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .child(v.label()),
            );
        }

        div()
            .h(px(42.0))
            .w_full()
            .px(px(10.0))
            .bg(theme::bg_base())
            .border_b_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("toggle-sidebar")
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(if self.config.sidebar_open {
                                theme::text_primary()
                            } else {
                                theme::text_muted()
                            })
                            .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.config.sidebar_open = !this.config.sidebar_open;
                                let _ = this.config.save_default();
                                cx.notify();
                            }))
                            .child(icon_colored(
                                "panel-left",
                                15.0,
                                if self.config.sidebar_open {
                                    theme::text_primary()
                                } else {
                                    theme::text_muted()
                                },
                            )),
                    )
                    .child(status_dot(theme::accent()))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_primary())
                            .child("Storycast"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_muted())
                            .child(format!("/ {ws_label}")),
                    ),
            )
            .child(switcher)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("open-palette")
                            .px(px(8.0))
                            .h(px(26.0))
                            .rounded(px(5.0))
                            .bg(theme::bg_surface())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.palette_open = !this.palette_open;
                                cx.notify();
                            }))
                            .child(icon_colored("search", 12.0, theme::text_muted()))
                            .child("⌘K"),
                    )
                    .child(badge(self.snapshot.status_label(), status_color))
                    .child(
                        div()
                            .id("toggle-inspector")
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(if self.inspector_open {
                                theme::text_primary()
                            } else {
                                theme::text_muted()
                            })
                            .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = !this.inspector_open;
                                cx.notify();
                            }))
                            .child(icon_colored(
                                "panel-right",
                                15.0,
                                if self.inspector_open {
                                    theme::text_primary()
                                } else {
                                    theme::text_muted()
                                },
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut ws_list = div().flex().flex_col().gap(px(4.0));
        if self.config.recent_workspaces.is_empty() {
            ws_list = ws_list.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child("No recent workspaces"),
            );
        } else {
            for ws in &self.config.recent_workspaces {
                let selected = self
                    .active_workspace
                    .as_ref()
                    .is_some_and(|a| a.descriptor_path == ws.descriptor_path);
                let ws_clone = ws.clone();
                ws_list = ws_list.child(
                    div()
                        .id(gpui::SharedString::from(format!("ws-{}", ws.name)))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(6.0))
                        .bg(if selected {
                            theme::bg_elevated()
                        } else {
                            theme::bg_base()
                        })
                        .border_1()
                        .border_color(if selected {
                            theme::border_strong()
                        } else {
                            theme::bg_base()
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active_workspace = Some(ws_clone.clone());
                            this.selected_worker_id = None;
                            this.selected_character_id = None;
                            this.sse_rx = None;
                            this.refresh_from_lock();
                            cx.notify();
                        }))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .overflow_hidden()
                        .child(status_dot(if selected && self.snapshot.is_running() {
                            theme::status_ok()
                        } else {
                            theme::status_idle()
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0))
                                .text_color(theme::text_primary())
                                .child(ws.title.clone()),
                        ),
                );
            }
        }

        div()
            .w(px(236.0))
            .h_full()
            .p(px(10.0))
            .bg(theme::bg_base())
            .border_r_1()
            .border_color(theme::border())
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(sidebar_primary_btn(
                                "sb-open-ws",
                                "folder-open",
                                "Open",
                                cx.listener(|this, _, _, cx| this.open_workspace_dialog(cx)),
                            ))
                            .child(sidebar_btn(
                                "sb-packs",
                                "package",
                                "Packs",
                                self.view == CenterView::Packs,
                                cx.listener(|this, _, _, cx| {
                                    this.view = CenterView::Packs;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_btn(
                                "sb-refresh",
                                "refresh",
                                "Refresh",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.refresh_from_lock();
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(section_title("WORKSPACES"))
                            .child(ws_list),
                    ),
            )
            .child(sidebar_btn(
                "sb-settings",
                "settings",
                "Settings",
                self.view == CenterView::Settings,
                cx.listener(|this, _, _, cx| {
                    this.view = CenterView::Settings;
                    cx.notify();
                }),
            ))
            .into_any_element()
    }
}

fn sidebar_primary_btn(
    id: &'static str,
    icon_name: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border_strong())
        .hover(|s| s.bg(theme::bg_elevated()).border_color(theme::text_muted()))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme::text_primary())
        .cursor_pointer()
        .on_click(on_click)
        .child(icon_colored(icon_name, 14.0, theme::text_primary()))
        .child(label)
}

fn sidebar_btn(
    id: &'static str,
    icon_name: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .bg(if active {
            theme::bg_elevated()
        } else {
            theme::bg_base()
        })
        .hover(|s| s.bg(theme::bg_elevated()).text_color(theme::text_primary()))
        .flex()
        .items_center()
        .gap(px(9.0))
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if active {
            theme::text_primary()
        } else {
            theme::text_secondary()
        })
        .cursor_pointer()
        .on_click(on_click)
        .child(icon_colored(
            icon_name,
            14.0,
            if active {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        ))
        .child(label)
}

impl Render for StorycastApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_sse_events();
        let ws_name = self.active_workspace.as_ref().map(|w| w.title.clone());
        let ws_dir = self
            .active_workspace
            .as_ref()
            .map(|w| w.dir.display().to_string());
        let registry_url = self.config.resolved_config().registry_url;
        let selected_worker = self
            .snapshot
            .selected_worker(self.selected_worker_id.as_deref())
            .cloned();

        let center: AnyElement = match self.view {
            CenterView::Fleet => ui::fleet::render_fleet(
                ws_name.as_deref(),
                &self.snapshot,
                self.selected_worker_id.as_deref(),
                cx.listener(|this, _, _, cx| this.open_workspace_dialog(cx)),
                cx.listener(|this, _, _, cx| this.start_or_refresh_local(cx)),
                cx.listener(|this, _, _, cx| {
                    this.inspector_open = true;
                    this.inspector_tab = InspectorTab::Inductor;
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| this.add_local_worker(cx)),
                {
                    let entity = cx.entity().downgrade();
                    move |worker_id, app| {
                        let _ = entity.update(app, |this, cx| {
                            this.selected_worker_id = Some(worker_id);
                            this.inspector_open = true;
                            this.inspector_tab = InspectorTab::Worker;
                            cx.notify();
                        });
                    }
                },
            ),
            CenterView::Pipeline => ui::pipeline::render_pipeline(
                &self.snapshot,
                self.failed_only,
                cx.listener(|this, _, _, cx| this.run_inductor_action("resume", cx)),
                cx.listener(|this, _, _, cx| this.run_inductor_action("pause", cx)),
                cx.listener(|this, _, _, cx| this.run_inductor_action("stop", cx)),
                cx.listener(|this, _, _, cx| {
                    this.failed_only = !this.failed_only;
                    cx.notify();
                }),
            ),
            CenterView::Cast => {
                let entity_sel = cx.entity().downgrade();
                let entity_play = cx.entity().downgrade();
                let entity_voice = cx.entity().downgrade();
                let entity_merge = cx.entity().downgrade();
                ui::cast::render_cast(
                    &self.snapshot,
                    self.selected_character_id.as_deref(),
                    move |id, app| {
                        let _ = entity_sel.update(app, |this, cx| {
                            this.load_character_segments(id, cx);
                        });
                    },
                    move |seg, app| {
                        let _ = entity_play.update(app, |this, cx| {
                            let dur = seg.duration.map(std::time::Duration::from_secs_f64);
                            this.player.load_track(
                                format!("Ch {} · {}", seg.chapter_ordinal, seg.line_id),
                                seg.text,
                                seg.audio_hash.map(PathBuf::from),
                                dur,
                            );
                            cx.notify();
                        });
                    },
                    move |id, app| {
                        let _ = entity_voice.update(app, |this, cx| {
                            this.preview_cast_impact(id, false, cx);
                        });
                    },
                    move |id, app| {
                        let _ = entity_merge.update(app, |this, cx| {
                            this.preview_cast_impact(id, true, cx);
                        });
                    },
                    cx.listener(|this, _, _, cx| this.confirm_cast_impact(cx)),
                    cx.listener(|this, _, _, cx| {
                        this.pending_cast_op = None;
                        this.snapshot.pending_impact = None;
                        cx.notify();
                    }),
                )
            }
            CenterView::Scripts => ui::scripts::render_scripts(
                ws_dir.as_deref(),
                &self.config.editor,
                cx.listener(|this, _, _, cx| this.open_scripts_in_editor(cx)),
            ),
            CenterView::Packs => {
                let entity_src = cx.entity().downgrade();
                ui::packs::render_packs(
                    &registry_url,
                    self.pack_source,
                    &self.snapshot.packs,
                    &self.snapshot.live_packs,
                    move |src, app| {
                        let _ = entity_src.update(app, |this, cx| {
                            this.pack_source = src;
                            cx.notify();
                        });
                    },
                    cx.listener(|this, _, _, cx| this.fetch_live_packs(cx)),
                )
            }
            CenterView::Settings => ui::settings::render_settings(
                &self.config,
                cx.listener(|this, _, _, cx| {
                    this.config.editor = match this.config.editor {
                        ExternalEditor::Zed => ExternalEditor::VsCode,
                        ExternalEditor::VsCode => ExternalEditor::Zed,
                        ExternalEditor::Custom(_) => ExternalEditor::Zed,
                    };
                    let _ = this.config.save_default();
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    this.config.keep_awake = !this.config.keep_awake;
                    this.keep_awake_guard.set_enabled(this.config.keep_awake);
                    let _ = this.config.save_default();
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    if let Err(e) = launcher::reveal_in_finder(&this.config.store_dir) {
                        this.status_message = Some(format!("Reveal failed: {e:#}"));
                    }
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| this.clear_preview_cache(cx)),
            ),
        };

        let mut middle = div().flex_1().w_full().flex().overflow_hidden();
        if self.config.sidebar_open {
            middle = middle.child(self.render_sidebar(cx));
        }
        middle = middle.child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .bg(theme::bg_base())
                .child(center),
        );
        if self.inspector_open {
            let entity_tab = cx.entity().downgrade();
            let entity_flt = cx.entity().downgrade();
            let entity_recheck = cx.entity().downgrade();
            let entity_drain = cx.entity().downgrade();
            let entity_chain = cx.entity().downgrade();
            middle = middle.child(ui::inspector::render_inspector(
                self.inspector_tab,
                self.log_filter,
                &self.snapshot,
                selected_worker.as_ref(),
                move |tab, app| {
                    let _ = entity_tab.update(app, |this, cx| {
                        this.inspector_tab = tab;
                        cx.notify();
                    });
                },
                move |lvl, app| {
                    let _ = entity_flt.update(app, |this, cx| {
                        this.log_filter = lvl;
                        cx.notify();
                    });
                },
                cx.listener(|this, _, _, cx| {
                    this.snapshot.stale_ignored = true;
                    cx.notify();
                }),
                move |id, app| {
                    let _ = entity_recheck.update(app, |this, cx| {
                        this.worker_direct_action(id, true, cx);
                    });
                },
                move |id, app| {
                    let _ = entity_drain.update(app, |this, cx| {
                        this.worker_direct_action(id, false, cx);
                    });
                },
                move |action, app| {
                    let _ = entity_chain.update(app, |this, cx| {
                        this.apply_chain_action(action, cx);
                    });
                },
                cx.listener(|this, _, _, cx| {
                    this.inspector_open = false;
                    cx.notify();
                }),
            ));
        }

        let mut root = div()
            .size_full()
            .bg(theme::bg_base())
            .text_color(theme::text_primary())
            .flex()
            .flex_col()
            .child(self.render_top_bar(cx));

        if let Some(msg) = &self.status_message {
            root = root.child(
                div()
                    .px(px(14.0))
                    .py(px(5.0))
                    .bg(theme::bg_elevated())
                    .border_b_1()
                    .border_color(theme::border())
                    .text_size(px(11.0))
                    .text_color(theme::text_secondary())
                    .child(msg.clone()),
            );
        }

        root = root.child(middle);
        if self.player.snapshot().source_path.is_some() {
            root = root.child(ui::player::render_player_bar(
                self.player.snapshot(),
                cx.listener(|this, _, _, cx| {
                    this.player.toggle_play();
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    this.player.seek_by_secs(-5);
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    this.player.seek_by_secs(5);
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    this.player.cycle_speed();
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    this.player.clear();
                    cx.notify();
                }),
            ));
        }

        if self.palette_open {
            root = root.child(
                div()
                    .absolute()
                    .top(px(64.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w(px(460.0))
                            .p(px(12.0))
                            .bg(theme::bg_surface())
                            .border_1()
                            .border_color(theme::border_strong())
                            .rounded(px(10.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(section_title("QUICK ACTIONS (CMD+K)"))
                            .child(sidebar_btn(
                                "pal-open",
                                "folder-open",
                                "Open",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.palette_open = false;
                                    this.open_workspace_dialog(cx);
                                }),
                            ))
                            .child(sidebar_btn(
                                "pal-fleet",
                                "network",
                                "Fleet",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.view = CenterView::Fleet;
                                    this.palette_open = false;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_btn(
                                "pal-pipeline",
                                "activity",
                                "Pipeline",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.view = CenterView::Pipeline;
                                    this.palette_open = false;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_btn(
                                "pal-cast",
                                "users",
                                "Cast Studio",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.view = CenterView::Cast;
                                    this.palette_open = false;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_btn(
                                "pal-close",
                                "x",
                                "Close",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.palette_open = false;
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }

        root
    }
}

fn main() {
    Application::new()
        .with_assets(StorycastAssets)
        .run(|cx: &mut App| {
            cx.activate(true);
            cx.on_action(|_: &Quit, cx| cx.quit());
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
        let _ = cx.open_window(options, |_window, cx| {
            let entity = cx.new(|_| StorycastApp::new());
            let weak = entity.downgrade();
            cx.spawn(async move |cx| loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(300))
                    .await;
                let keep_going = weak
                    .update(cx, |this, cx| {
                        let a = this.poll_starting_inductor();
                        let b = this.drain_sse_events();
                        if a || b {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            })
            .detach();
            entity
        });
    });
}
