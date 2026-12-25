//! Storycast standalone GPUI desktop studio.

pub(crate) mod app_config;
pub(crate) mod audio;
pub(crate) mod client;
pub(crate) mod launcher;
pub(crate) mod state;
pub(crate) mod theme;
pub(crate) mod ui;

use app_config::{AppConfig, ExternalEditor, RecentWorkspace};
use audio::PlayerController;
use client::{InductorClient, WorkerClient};
use gpui::{
    div, prelude::*, px, AnyElement, App, Application, Bounds, Context, Window, WindowBounds,
    WindowOptions,
};
use launcher::LockStatus;
use state::{CenterView, InspectorTab, PackSource, WorkspaceSnapshot};
use std::path::PathBuf;
use std::sync::Arc;
use ui::widgets::{badge, section_title, status_dot};

struct StorycastApp {
    rt: Arc<tokio::runtime::Runtime>,
    config: AppConfig,
    active_workspace: Option<RecentWorkspace>,
    snapshot: WorkspaceSnapshot,
    view: CenterView,
    inspector_tab: InspectorTab,
    inspector_open: bool,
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
        let mut app = Self {
            rt,
            config,
            active_workspace,
            snapshot: WorkspaceSnapshot::default(),
            view: CenterView::Fleet,
            inspector_tab: InspectorTab::Inductor,
            inspector_open: true,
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

    fn refresh_from_lock(&mut self) {
        let Some(ws) = self.active_workspace.clone() else {
            self.snapshot = WorkspaceSnapshot::default();
            return;
        };
        match launcher::inspect_lock(&ws.dir) {
            LockStatus::Running(lock) => {
                if let Ok(client) = InductorClient::from_lock(&lock) {
                    let rt = self.rt.clone();
                    let fetched = rt.block_on(async move {
                        let health = client.health().await.ok();
                        let workers = client.workers().await.unwrap_or_default();
                        let chapters = client.chapters().await.unwrap_or_default();
                        let logs = client
                            .logs(&bm_protocol::LogFilter {
                                limit: Some(80),
                                ..Default::default()
                            })
                            .await
                            .unwrap_or_default();
                        let packs = client.registry_packs().await.unwrap_or_default();
                        let characters = client.characters().await.unwrap_or_default();
                        (
                            health,
                            workers,
                            chapters,
                            logs,
                            packs,
                            characters,
                            client.base_url().to_owned(),
                        )
                    });
                    let (health, workers, chapters, logs, packs, characters, url) = fetched;
                    self.snapshot.inductor_online = health.is_some();
                    self.snapshot.run_state = health
                        .as_ref()
                        .map(|h| h.state.clone())
                        .unwrap_or_else(|| "offline".to_owned());
                    self.snapshot.inductor_version = health.map(|h| h.version);
                    self.snapshot.inductor_url = Some(url);
                    self.snapshot.workers = workers;
                    self.snapshot.chapters = chapters;
                    self.snapshot.logs = logs;
                    self.snapshot.packs = packs;
                    self.snapshot.characters = characters;
                    if self.selected_worker_id.is_none() {
                        self.selected_worker_id =
                            self.snapshot.workers.first().map(|w| w.worker_id.clone());
                    }
                    if self.selected_character_id.is_none() {
                        self.selected_character_id =
                            self.snapshot.characters.first().map(|c| c.id.clone());
                    }
                    self.status_message = None;
                }
            }
            LockStatus::Stale(_) => {
                self.snapshot.inductor_online = false;
                self.snapshot.stale_notice = Some(
                    "Found a stale .inductor.lock from an exited process. Click Start Local Inductor to recover."
                        .to_owned(),
                );
            }
            LockStatus::Absent => {
                self.snapshot.inductor_online = false;
                self.snapshot.inductor_url = None;
            }
        }
    }

    fn start_or_refresh_local(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.inductor_online {
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        let Some(ws) = self.active_workspace.clone() else {
            self.status_message = Some("Select or add a workspace first.".to_owned());
            cx.notify();
            return;
        };
        let Some(bm_bin) = launcher::find_bm_binary(&self.config.store_dir) else {
            self.status_message =
                Some("bm binary not found in ~/.storycast/bin or PATH.".to_owned());
            cx.notify();
            return;
        };
        match launcher::spawn_local_inductor(&bm_bin, &self.config.store_dir, &ws.dir) {
            Ok(_) => {
                self.status_message = Some(format!("Starting local Inductor for {}…", ws.title));
                std::thread::sleep(std::time::Duration::from_millis(350));
                self.refresh_from_lock();
            }
            Err(e) => {
                self.status_message = Some(format!("Failed to spawn Inductor: {e:#}"));
            }
        }
        cx.notify();
    }

    fn run_inductor_action(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            self.status_message = Some("Inductor is not running.".to_owned());
            cx.notify();
            return;
        };
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let res = self.rt.block_on(async move {
                match action {
                    "resume" => client.resume().await,
                    "pause" => client.pause().await,
                    "stop" => client.stop().await,
                    _ => Ok("idle".to_owned()),
                }
            });
            match res {
                Ok(next) => {
                    self.snapshot.run_state = next;
                    self.refresh_from_lock();
                }
                Err(e) => self.status_message = Some(format!("Action failed: {e:#}")),
            }
        }
        cx.notify();
    }

    fn worker_direct_action(&mut self, worker_id: String, recheck: bool, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        if let Ok(ind) = InductorClient::from_lock(&lock) {
            let res = self.rt.block_on(async move {
                let grant = ind
                    .mint_worker_token(&worker_id, bm_protocol::GrantScope::Admin, Some(120))
                    .await?;
                let worker = WorkerClient::from_grant(&grant)?;
                if recheck {
                    worker.recheck_capabilities().await
                } else {
                    worker.toggle_drain().await
                }
            });
            match res {
                Ok(updated) => {
                    if let Some(slot) = self
                        .snapshot
                        .workers
                        .iter_mut()
                        .find(|w| w.worker_id == updated.worker_id)
                    {
                        *slot = updated;
                    }
                    self.status_message = Some(if recheck {
                        "Capabilities re-checked.".to_owned()
                    } else {
                        "Worker drain state updated.".to_owned()
                    });
                }
                Err(e) => self.status_message = Some(format!("Worker action failed: {e:#}")),
            }
        }
        cx.notify();
    }

    fn load_character_segments(&mut self, character_id: String, cx: &mut Context<Self>) {
        self.selected_character_id = Some(character_id.clone());
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let res = self
                .rt
                .block_on(async move { client.character_segments(&character_id, 0, 50).await });
            match res {
                Ok(page) => self.snapshot.segments = Some(page),
                Err(e) => self.status_message = Some(format!("Segment fetch failed: {e:#}")),
            }
        }
        cx.notify();
    }

    fn preview_cast_impact(&mut self, character_id: String, is_merge: bool, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        let other = self
            .snapshot
            .characters
            .iter()
            .find(|c| c.id != character_id)
            .map(|c| c.id.clone());
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let res = self.rt.block_on(async move {
                if is_merge {
                    let target = other.ok_or_else(|| anyhow::anyhow!("no second character to merge into"))?;
                    client.merge_characters(&character_id, &target, true).await
                } else {
                    client
                        .replace_character_voice(&character_id, "preview", true, true)
                        .await
                }
            });
            match res {
                Ok(impact) => {
                    let label = if is_merge {
                        "Character Merge"
                    } else {
                        "Voice Replace"
                    };
                    self.snapshot.pending_impact = Some((label.to_owned(), impact));
                }
                Err(e) => self.status_message = Some(format!("Impact preview failed: {e:#}")),
            }
        }
        cx.notify();
    }

    fn fetch_live_packs(&mut self, cx: &mut Context<Self>) {
        let url = self.config.resolved_config().registry_url;
        let res = self
            .rt
            .block_on(async move { client::fetch_live_registry(&url).await });
        match res {
            Ok(list) => {
                self.snapshot.live_packs = list;
                self.pack_source = PackSource::LiveR2;
                self.status_message = Some(format!(
                    "Loaded {} pack(s) from live R2 registry.",
                    self.snapshot.live_packs.len()
                ));
            }
            Err(e) => {
                self.status_message = Some(format!("Live R2 fetch failed (offline?): {e:#}"));
            }
        }
        cx.notify();
    }

    fn open_scripts_in_editor(&mut self, cx: &mut Context<Self>) {
        let target = self
            .active_workspace
            .as_ref()
            .map(|w| w.dir.join("scripts"))
            .unwrap_or_else(|| PathBuf::from("."));
        if let Err(e) = launcher::open_in_editor(&self.config.editor, &target) {
            self.status_message = Some(format!("Could not open editor: {e:#}"));
        }
        cx.notify();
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
            CenterView::Fleet,
            CenterView::Pipeline,
            CenterView::Cast,
            CenterView::Scripts,
        ];
        let mut switcher = div().flex().items_center().gap(px(4.0));
        for v in switcher_views {
            let active = self.view == v;
            switcher = switcher.child(
                div()
                    .id(gpui::SharedString::from(format!("nav-{}", v.label())))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(if active {
                        theme::bg_elevated()
                    } else {
                        theme::bg_base()
                    })
                    .text_size(px(12.0))
                    .text_color(if active {
                        theme::text_primary()
                    } else {
                        theme::text_muted()
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view = v;
                        cx.notify();
                    }))
                    .child(v.label()),
            );
        }

        div()
            .h(px(42.0))
            .w_full()
            .px(px(12.0))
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
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("toggle-sidebar")
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(theme::bg_surface())
                            .border_1()
                            .border_color(theme::border())
                            .text_size(px(11.0))
                            .text_color(theme::text_secondary())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.config.sidebar_open = !this.config.sidebar_open;
                                let _ = this.config.save_default();
                                cx.notify();
                            }))
                            .child("Sidebar"),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme::text_primary())
                            .child("Storycast"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::text_muted())
                            .child(format!("/ {ws_label}")),
                    ),
            )
            .child(switcher)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("open-palette")
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(theme::bg_surface())
                            .border_1()
                            .border_color(theme::border())
                            .text_size(px(11.0))
                            .text_color(theme::text_muted())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.palette_open = !this.palette_open;
                                cx.notify();
                            }))
                            .child("Cmd+K"),
                    )
                    .child(badge(self.snapshot.status_label(), status_color))
                    .child(
                        div()
                            .id("toggle-inspector")
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(theme::bg_surface())
                            .border_1()
                            .border_color(theme::border())
                            .text_size(px(11.0))
                            .text_color(theme::text_secondary())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = !this.inspector_open;
                                cx.notify();
                            }))
                            .child("Inspector"),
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
                            this.refresh_from_lock();
                            cx.notify();
                        }))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(status_dot(if selected && self.snapshot.is_running() {
                            theme::status_ok()
                        } else {
                            theme::status_idle()
                        }))
                        .child(
                            div()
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
                            .child(sidebar_btn(
                                "sb-packs",
                                "Packs",
                                self.view == CenterView::Packs,
                                cx.listener(|this, _, _, cx| {
                                    this.view = CenterView::Packs;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_btn(
                                "sb-refresh",
                                "Refresh Workspace",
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

fn sidebar_btn(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(6.0))
        .bg(if active {
            theme::bg_elevated()
        } else {
            theme::bg_surface()
        })
        .border_1()
        .border_color(if active {
            theme::border_strong()
        } else {
            theme::border()
        })
        .text_size(px(12.0))
        .text_color(theme::text_primary())
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
}

impl Render for StorycastApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                cx.listener(|this, _, _, cx| this.start_or_refresh_local(cx)),
                cx.listener(|this, _, _, cx| {
                    this.inspector_open = true;
                    this.inspector_tab = InspectorTab::Inductor;
                    cx.notify();
                }),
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
                    cx.listener(|this, _, _, cx| {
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
                    let _ = this.config.save_default();
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    if let Err(e) = launcher::reveal_in_finder(&this.config.store_dir) {
                        this.status_message = Some(format!("Reveal failed: {e:#}"));
                    }
                    cx.notify();
                }),
            ),
        };

        let mut middle = div().flex_1().w_full().flex().overflow_hidden();
        if self.config.sidebar_open {
            middle = middle.child(self.render_sidebar(cx));
        }
        middle = middle.child(div().flex_1().h_full().bg(theme::bg_base()).child(center));
        if self.inspector_open {
            let entity_tab = cx.entity().downgrade();
            let entity_recheck = cx.entity().downgrade();
            let entity_drain = cx.entity().downgrade();
            middle = middle.child(ui::inspector::render_inspector(
                self.inspector_tab,
                &self.snapshot,
                selected_worker.as_ref(),
                move |tab, app| {
                    let _ = entity_tab.update(app, |this, cx| {
                        this.inspector_tab = tab;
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

        root = root.child(middle).child(ui::player::render_player_bar(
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
        ));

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
                                "pal-fleet",
                                "Go to Fleet",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.view = CenterView::Fleet;
                                    this.palette_open = false;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_btn(
                                "pal-pipeline",
                                "Go to Pipeline",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.view = CenterView::Pipeline;
                                    this.palette_open = false;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_btn(
                                "pal-close",
                                "Close Palette",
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
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, gpui::size(px(1280.0), px(800.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        let _ = cx.open_window(options, |_window, cx| cx.new(|_| StorycastApp::new()));
    });
}
