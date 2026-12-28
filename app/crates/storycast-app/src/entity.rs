//! Unified entity references, `Inspectable` / `Actionable` traits, and exclusive overlays.

use crate::dispatch::{AppAction, Dispatch};
use crate::state::WorkspaceSnapshot;
use crate::theme;
use gpui::{AnyElement, Point, Pixels, Rgba};

/// Semantic visual tone shared by status banners, badges, buttons, and menu rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Muted,
    Accent,
    Ok,
    Warn,
    Err,
}

impl Tone {
    pub fn color(self) -> Rgba {
        match self {
            Tone::Neutral => theme::text_primary(),
            Tone::Muted => theme::text_muted(),
            Tone::Accent => theme::accent(),
            Tone::Ok => theme::status_ok(),
            Tone::Warn => theme::status_warn(),
            Tone::Err => theme::status_err(),
        }
    }
}

/// Stable reference to any selectable/inspectable studio entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityRef {
    Conductor,
    Worker(String),
    SavedWorker(String),
    Chapter(usize),
    Character(String),
}

/// Single entry inside a right-click context menu.
#[derive(Debug, Clone)]
pub struct ContextMenuItem {
    pub id: &'static str,
    pub icon: &'static str,
    pub label: &'static str,
    pub tone: Tone,
    pub action: AppAction,
}

/// Exclusive floating overlay state (only one modal or menu open at a time).
#[derive(Debug, Clone)]
pub enum Overlay {
    ContextMenu {
        target: EntityRef,
        pos: Point<Pixels>,
    },
    AddWorker,
    ConnectRemote,
    CommandPalette,
    QuitConfirm,
}

/// Any studio entity that can present a right-click context menu.
pub trait Actionable {
    fn menu_title(&self, snap: &WorkspaceSnapshot) -> String;
    fn context_menu(&self, snap: &WorkspaceSnapshot) -> Vec<ContextMenuItem>;
}

/// Any studio entity that can render its detail pane in the right Inspector.
pub trait Inspectable {
    fn inspector_icon(&self) -> &'static str;
    fn inspector_title(&self, snap: &WorkspaceSnapshot) -> String;
    fn render_details(
        &self,
        snap: &WorkspaceSnapshot,
        dispatch: &Dispatch,
        starting_conductor: bool,
    ) -> AnyElement;
}

impl Actionable for EntityRef {
    fn menu_title(&self, snap: &WorkspaceSnapshot) -> String {
        match self {
            EntityRef::Conductor => "Conductor".to_owned(),
            EntityRef::Worker(id) => snap
                .workers
                .iter()
                .find(|w| w.worker_id == *id)
                .map(|w| format!("@{}", w.alias))
                .unwrap_or_else(|| id.clone()),
            EntityRef::SavedWorker(alias) => format!("@{alias}"),
            EntityRef::Chapter(ord) => snap
                .chapters
                .iter()
                .find(|c| c.ordinal == *ord)
                .map(|c| {
                    if c.title.is_empty() {
                        format!("#{ord}")
                    } else {
                        format!("#{ord} · {}", c.title)
                    }
                })
                .unwrap_or_else(|| format!("#{ord}")),
            EntityRef::Character(cid) => snap
                .characters
                .iter()
                .find(|c| c.id == *cid)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| cid.clone()),
        }
    }

    fn context_menu(&self, snap: &WorkspaceSnapshot) -> Vec<ContextMenuItem> {
        match self {
            EntityRef::Conductor => {
                if snap.conductor_online {
                    vec![
                        ContextMenuItem {
                            id: "ctx-cond-stop",
                            icon: "power",
                            label: "Stop Conductor",
                            tone: Tone::Warn,
                            action: AppAction::ShutdownConductor {
                                shutdown_workers: false,
                            },
                        },
                        ContextMenuItem {
                            id: "ctx-cond-stop-all",
                            icon: "power",
                            label: "Stop All",
                            tone: Tone::Err,
                            action: AppAction::ShutdownConductor {
                                shutdown_workers: true,
                            },
                        },
                    ]
                } else if !snap.conductor_connecting {
                    vec![ContextMenuItem {
                        id: "ctx-cond-start",
                        icon: "play",
                        label: "Start Conductor",
                        tone: Tone::Ok,
                        action: AppAction::StartConductor,
                    }]
                } else {
                    Vec::new()
                }
            }
            EntityRef::Worker(wid) => {
                let Some(w) = snap.workers.iter().find(|w| w.worker_id == *wid) else {
                    return Vec::new();
                };
                if w.online {
                    vec![
                        ContextMenuItem {
                            id: "ctx-disconnect",
                            icon: "unplug",
                            label: "Disconnect",
                            tone: Tone::Warn,
                            action: AppAction::DisconnectWorker {
                                worker_id: wid.clone(),
                                shutdown: false,
                            },
                        },
                        ContextMenuItem {
                            id: "ctx-drain",
                            icon: "pause",
                            label: if w.draining { "Resume" } else { "Drain" },
                            tone: Tone::Neutral,
                            action: AppAction::ToggleDrainWorker(wid.clone()),
                        },
                        ContextMenuItem {
                            id: "ctx-recheck",
                            icon: "refresh",
                            label: "Re-check Caps",
                            tone: Tone::Muted,
                            action: AppAction::RecheckWorker(wid.clone()),
                        },
                        ContextMenuItem {
                            id: "ctx-shutdown",
                            icon: "power",
                            label: "Shutdown",
                            tone: Tone::Err,
                            action: AppAction::DisconnectWorker {
                                worker_id: wid.clone(),
                                shutdown: true,
                            },
                        },
                    ]
                } else {
                    vec![
                        ContextMenuItem {
                            id: "ctx-connect",
                            icon: "play",
                            label: "Connect",
                            tone: Tone::Ok,
                            action: AppAction::ConnectWorker(wid.clone()),
                        },
                        ContextMenuItem {
                            id: "ctx-shutdown-sb",
                            icon: "power",
                            label: "Shutdown",
                            tone: Tone::Err,
                            action: AppAction::DisconnectWorker {
                                worker_id: wid.clone(),
                                shutdown: true,
                            },
                        },
                        ContextMenuItem {
                            id: "ctx-remove-sb",
                            icon: "trash",
                            label: "Remove",
                            tone: Tone::Muted,
                            action: AppAction::RemoveSavedWorker(w.alias.clone()),
                        },
                    ]
                }
            }
            EntityRef::SavedWorker(alias) => vec![
                ContextMenuItem {
                    id: "ctx-wake",
                    icon: "play",
                    label: "Wake / Connect",
                    tone: Tone::Ok,
                    action: AppAction::WakeSavedWorker(alias.clone()),
                },
                ContextMenuItem {
                    id: "ctx-remove-off",
                    icon: "trash",
                    label: "Remove",
                    tone: Tone::Err,
                    action: AppAction::RemoveSavedWorker(alias.clone()),
                },
            ],
            EntityRef::Chapter(ord) => {
                let mut items = vec![ContextMenuItem {
                    id: "ctx-ch-inspect",
                    icon: "activity",
                    label: "Inspect",
                    tone: Tone::Neutral,
                    action: AppAction::Inspect(EntityRef::Chapter(*ord)),
                }];
                if let Some(ch) = snap.chapters.iter().find(|c| c.ordinal == *ord) {
                    if ch.audio_hash.is_some() {
                        items.push(ContextMenuItem {
                            id: "ctx-ch-play",
                            icon: "play",
                            label: "Play Audio",
                            tone: Tone::Accent,
                            action: AppAction::PlayChapter(ch.clone()),
                        });
                    }
                    if snap.chapter_is_failed(ch) {
                        items.push(ContextMenuItem {
                            id: "ctx-ch-retry",
                            icon: "refresh",
                            label: "Retry",
                            tone: Tone::Warn,
                            action: AppAction::RetryChapter {
                                chapter_id: ch.id.clone(),
                                ordinal: *ord,
                            },
                        });
                    }
                }
                items
            }
            EntityRef::Character(cid) => vec![
                ContextMenuItem {
                    id: "ctx-char-voice",
                    icon: "volume-2",
                    label: "Replace Voice",
                    tone: Tone::Accent,
                    action: AppAction::SetCastPicker(Some(
                        crate::state::CastPicker::Voice {
                            character_id: cid.clone(),
                            selected: None,
                        },
                    )),
                },
                ContextMenuItem {
                    id: "ctx-char-merge",
                    icon: "users",
                    label: "Merge Into…",
                    tone: Tone::Neutral,
                    action: AppAction::SetCastPicker(Some(
                        crate::state::CastPicker::Merge {
                            from_id: cid.clone(),
                        },
                    )),
                },
            ],
        }
    }
}

impl Inspectable for EntityRef {
    fn inspector_icon(&self) -> &'static str {
        match self {
            EntityRef::Conductor => "conductor",
            EntityRef::Worker(_) | EntityRef::SavedWorker(_) => "instrument",
            EntityRef::Chapter(_) => "scroll-text",
            EntityRef::Character(_) => "users",
        }
    }

    fn inspector_title(&self, snap: &WorkspaceSnapshot) -> String {
        self.menu_title(snap)
    }

    fn render_details(
        &self,
        snap: &WorkspaceSnapshot,
        dispatch: &Dispatch,
        starting_conductor: bool,
    ) -> AnyElement {
        match self {
            EntityRef::Conductor | EntityRef::Character(_) => {
                crate::ui::inspector::conductor::render(snap, dispatch)
            }
            EntityRef::Worker(wid) => {
                let worker = snap.workers.iter().find(|w| w.worker_id == *wid);
                let engine = active_engine(snap);
                crate::ui::inspector::worker::render(worker, engine, dispatch)
            }
            EntityRef::SavedWorker(alias) => {
                let worker = snap.workers.iter().find(|w| w.alias == *alias);
                let engine = active_engine(snap);
                crate::ui::inspector::worker::render(worker, engine, dispatch)
            }
            EntityRef::Chapter(ord) => {
                let ch = snap.chapters.iter().find(|c| c.ordinal == *ord);
                crate::ui::inspector::chapter::render(snap, ch, dispatch, starting_conductor)
            }
        }
    }
}

fn active_engine(snap: &WorkspaceSnapshot) -> Option<&str> {
    snap.settings
        .pointer("/models/engine")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
}
