//! Unified entity references, `Inspectable` / `Actionable` traits, and exclusive overlays.

use crate::app_config::AppConfig;
use crate::audio::PlayerSnapshot;
use crate::dispatch::{AppAction, Dispatch};
use crate::state::{
    CastMergeModal, ChapterCompositionModal, ChapterStagesModal, ManualStepModal, VoiceStudioModal,
    WorkspaceSnapshot,
};
use crate::theme;
use crate::ui::modal::ConfirmModalSpec;
use gpui::{AnyElement, Pixels, Point, Rgba};
use std::path::{Path, PathBuf};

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

/// Segment metadata carried into segment context menus and modals.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentRef {
    pub chapter_id: String,
    pub chapter_ordinal: usize,
    pub chapter_title: String,
    pub line_id: String,
    pub speaker: String,
    pub speaker_name: String,
    pub voice: Option<String>,
    pub text: String,
    pub audio_hash: Option<String>,
    pub duration: Option<f64>,
}

/// Stable reference to any selectable/inspectable/menuable studio entity.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityRef {
    Conductor,
    Worker(String),
    SavedWorker(String),
    Chapter(usize),
    Character(String),
    Segment(Box<SegmentRef>),
    LocalWorkspace(PathBuf),
    RemoteWorkspace(String),
}

/// Single entry inside a right-click or `...` context menu.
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
    Confirm(Box<ConfirmModalSpec>),
    ChapterStages(ChapterStagesModal),
    ManualStep(Box<ManualStepModal>),
    ChapterComposition(ChapterCompositionModal),
    VoiceStudio(Box<VoiceStudioModal>),
    CastMerge(CastMergeModal),
    AddWorker,
    ConnectRemote,
    CommandPalette,
    QuitConfirm,
}

/// Any studio entity that can present a right-click or `...` context menu.
pub trait Actionable {
    fn menu_title(&self, snap: &WorkspaceSnapshot, config: &AppConfig) -> String;
    fn context_menu(
        &self,
        snap: &WorkspaceSnapshot,
        config: &AppConfig,
        active_local: Option<&Path>,
        active_remote: Option<&str>,
    ) -> Vec<ContextMenuItem>;
}

/// Any studio entity that can render its detail pane in the right Inspector.
pub trait Inspectable {
    fn inspector_icon(&self) -> &'static str;
    fn inspector_title(&self, snap: &WorkspaceSnapshot) -> String;
    fn render_details(
        &self,
        snap: &WorkspaceSnapshot,
        player: &PlayerSnapshot,
        dispatch: &Dispatch,
        starting_conductor: bool,
    ) -> AnyElement;
}

impl Actionable for EntityRef {
    fn menu_title(&self, snap: &WorkspaceSnapshot, config: &AppConfig) -> String {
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
            EntityRef::Segment(seg) => {
                let short = seg.line_id.rsplit(':').next().unwrap_or(&seg.line_id);
                format!("#{} · {}", seg.chapter_ordinal, short)
            }
            EntityRef::LocalWorkspace(path) => config
                .recent_workspaces
                .iter()
                .find(|w| w.descriptor_path == *path)
                .map(|w| w.title.clone())
                .unwrap_or_else(|| "Workspace".to_owned()),
            EntityRef::RemoteWorkspace(name) => format!("Remote · {name}"),
        }
    }

    fn context_menu(
        &self,
        snap: &WorkspaceSnapshot,
        config: &AppConfig,
        active_local: Option<&Path>,
        active_remote: Option<&str>,
    ) -> Vec<ContextMenuItem> {
        match self {
            EntityRef::Conductor => {
                if snap.conductor_online {
                    vec![
                        ContextMenuItem {
                            id: "ctx-cond-stop",
                            icon: "power",
                            label: "Stop Conductor",
                            tone: Tone::Warn,
                            action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                                title: "Stop Conductor?".to_owned(),
                                message: "Stop the conductor process (workers stay running)."
                                    .to_owned(),
                                detail: None,
                                confirm_label: "Stop Conductor".to_owned(),
                                tone: Tone::Warn,
                                action: Box::new(AppAction::ShutdownConductor {
                                    shutdown_workers: false,
                                }),
                            })),
                        },
                        ContextMenuItem {
                            id: "ctx-cond-stop-all",
                            icon: "power",
                            label: "Stop All",
                            tone: Tone::Err,
                            action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                                title: "Stop Conductor & all workers?".to_owned(),
                                message:
                                    "Shut down the conductor and terminate every connected worker."
                                        .to_owned(),
                                detail: None,
                                confirm_label: "Stop All".to_owned(),
                                tone: Tone::Err,
                                action: Box::new(AppAction::ShutdownConductor {
                                    shutdown_workers: true,
                                }),
                            })),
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
                let shutdown_item = ContextMenuItem {
                    id: "ctx-shutdown",
                    icon: "power",
                    label: "Shutdown",
                    tone: Tone::Err,
                    action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: format!("Shutdown @{}?", w.alias),
                        message: "Terminate the worker process on its host.".to_owned(),
                        detail: None,
                        confirm_label: "Shutdown".to_owned(),
                        tone: Tone::Err,
                        action: Box::new(AppAction::DisconnectWorker {
                            worker_id: wid.clone(),
                            shutdown: true,
                        }),
                    })),
                };
                if w.online {
                    vec![
                        ContextMenuItem {
                            id: "ctx-disconnect",
                            icon: "unplug",
                            label: "Disconnect",
                            tone: Tone::Warn,
                            action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                                title: format!("Disconnect @{}?", w.alias),
                                message: "Disconnect this worker from the conductor.".to_owned(),
                                detail: None,
                                confirm_label: "Disconnect".to_owned(),
                                tone: Tone::Warn,
                                action: Box::new(AppAction::DisconnectWorker {
                                    worker_id: wid.clone(),
                                    shutdown: false,
                                }),
                            })),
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
                        shutdown_item,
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
                        shutdown_item,
                        ContextMenuItem {
                            id: "ctx-remove-sb",
                            icon: "trash",
                            label: "Remove",
                            tone: Tone::Err,
                            action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                                title: format!("Remove saved worker @{}?", w.alias),
                                message: "Remove this worker from workspace settings.".to_owned(),
                                detail: None,
                                confirm_label: "Remove".to_owned(),
                                tone: Tone::Err,
                                action: Box::new(AppAction::RemoveSavedWorker(w.alias.clone())),
                            })),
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
                    action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: format!("Remove saved worker @{alias}?"),
                        message: "Remove this saved worker from workspace settings.".to_owned(),
                        detail: None,
                        confirm_label: "Remove".to_owned(),
                        tone: Tone::Err,
                        action: Box::new(AppAction::RemoveSavedWorker(alias.clone())),
                    })),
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
                    items.push(ContextMenuItem {
                        id: "ctx-ch-stages",
                        icon: "layers",
                        label: "Stages & Graph",
                        tone: Tone::Accent,
                        action: AppAction::OpenChapterStagesModal {
                            chapter_id: ch.id.clone(),
                            ordinal: *ord,
                        },
                    });
                    items.push(ContextMenuItem {
                        id: "ctx-ch-comp",
                        icon: "file-text",
                        label: "Open Script",
                        tone: Tone::Neutral,
                        action: AppAction::OpenChapterCompositionModal {
                            chapter_id: ch.id.clone(),
                            ordinal: *ord,
                        },
                    });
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
                    action: AppAction::OpenVoiceStudioForCharacter(cid.clone()),
                },
                ContextMenuItem {
                    id: "ctx-char-merge",
                    icon: "users",
                    label: "Merge Into…",
                    tone: Tone::Warn,
                    action: AppAction::OpenCastMergeModal(cid.clone()),
                },
            ],
            EntityRef::Segment(seg) => {
                let short = seg.line_id.rsplit(':').next().unwrap_or(&seg.line_id);
                vec![
                    ContextMenuItem {
                        id: "ctx-seg-try-voice",
                        icon: "sparkles",
                        label: "Try other voice…",
                        tone: Tone::Accent,
                        action: AppAction::OpenVoiceStudioForSegment(seg.clone()),
                    },
                    ContextMenuItem {
                        id: "ctx-seg-retake",
                        icon: "rotate-ccw",
                        label: "Retake segment",
                        tone: Tone::Warn,
                        action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                            title: format!("Retake segment #{}:{}?", seg.chapter_ordinal, short),
                            message: "Revoke this take on the conductor and mark the chapter mix for re-synthesis.".to_owned(),
                            detail: Some(seg.text.clone()),
                            confirm_label: "Retake".to_owned(),
                            tone: Tone::Warn,
                            action: Box::new(AppAction::RetakeSegment {
                                chapter_id: seg.chapter_id.clone(),
                                line_id: seg.line_id.clone(),
                            }),
                        })),
                    },
                ]
            }
            EntityRef::LocalWorkspace(path) => {
                let is_active = active_local.is_some_and(|p| p == path.as_path());
                let is_online = is_active && snap.conductor_online;
                let title = config
                    .recent_workspaces
                    .iter()
                    .find(|w| w.descriptor_path == *path)
                    .map(|w| w.title.clone())
                    .unwrap_or_else(|| "this workspace".to_owned());
                let mut items = vec![ContextMenuItem {
                    id: "ctx-ws-select",
                    icon: "folder-open",
                    label: "Select",
                    tone: Tone::Neutral,
                    action: AppAction::SelectRecentWorkspace(path.clone()),
                }];
                if is_online {
                    items.push(ContextMenuItem {
                        id: "ctx-ws-stop",
                        icon: "power",
                        label: "Stop Conductor",
                        tone: Tone::Warn,
                        action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                            title: format!("Stop conductor for {title}?"),
                            message: "Stop the running local conductor process.".to_owned(),
                            detail: None,
                            confirm_label: "Stop".to_owned(),
                            tone: Tone::Warn,
                            action: Box::new(AppAction::ShutdownConductor {
                                shutdown_workers: false,
                            }),
                        })),
                    });
                } else {
                    items.push(ContextMenuItem {
                        id: "ctx-ws-start",
                        icon: "play",
                        label: "Start Conductor",
                        tone: Tone::Ok,
                        action: AppAction::StartLocalWorkspace(path.clone()),
                    });
                }
                items.push(ContextMenuItem {
                    id: "ctx-ws-reveal",
                    icon: "external-link",
                    label: "Reveal Folder",
                    tone: Tone::Muted,
                    action: AppAction::RevealWorkspaceDir(path.clone()),
                });
                items.push(ContextMenuItem {
                    id: "ctx-ws-remove",
                    icon: "trash",
                    label: "Remove from Recent",
                    tone: Tone::Err,
                    action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: format!("Remove {title} from Recent?"),
                        message: "Removes the shortcut from the sidebar (files on disk are untouched).".to_owned(),
                        detail: None,
                        confirm_label: "Remove".to_owned(),
                        tone: Tone::Err,
                        action: Box::new(AppAction::RemoveRecentWorkspace(path.clone())),
                    })),
                });
                items
            }
            EntityRef::RemoteWorkspace(name) => {
                let is_active = active_remote == Some(name.as_str());
                let is_online = is_active && snap.conductor_online;
                let has_ws = config
                    .remote_conductors
                    .iter()
                    .find(|r| r.name == *name)
                    .and_then(|r| r.remote_workspace.as_deref())
                    .is_some_and(|w| !w.trim().is_empty());
                let mut items = Vec::new();
                if is_online {
                    items.push(ContextMenuItem {
                        id: "ctx-rem-disc",
                        icon: "unplug",
                        label: "Disconnect",
                        tone: Tone::Warn,
                        action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                            title: format!("Disconnect from {name}?"),
                            message: "Close the SSH tunnel and detach from this remote conductor."
                                .to_owned(),
                            detail: None,
                            confirm_label: "Disconnect".to_owned(),
                            tone: Tone::Warn,
                            action: Box::new(AppAction::DisconnectRemote(name.clone())),
                        })),
                    });
                    items.push(ContextMenuItem {
                        id: "ctx-rem-stop",
                        icon: "power",
                        label: "Stop Conductor",
                        tone: Tone::Err,
                        action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                            title: format!("Stop remote conductor {name}?"),
                            message: "Shut down the remote conductor process on the server."
                                .to_owned(),
                            detail: None,
                            confirm_label: "Stop Conductor".to_owned(),
                            tone: Tone::Err,
                            action: Box::new(AppAction::ShutdownConductor {
                                shutdown_workers: false,
                            }),
                        })),
                    });
                } else {
                    items.push(ContextMenuItem {
                        id: "ctx-rem-connect",
                        icon: "external-link",
                        label: "Connect",
                        tone: Tone::Accent,
                        action: AppAction::ConnectRemoteNow(name.clone()),
                    });
                    if has_ws {
                        items.push(ContextMenuItem {
                            id: "ctx-rem-start",
                            icon: "play",
                            label: "Start Remote",
                            tone: Tone::Ok,
                            action: AppAction::StartRemoteNow(name.clone()),
                        });
                    }
                }
                items.push(ContextMenuItem {
                    id: "ctx-rem-delete",
                    icon: "trash",
                    label: "Delete Remote",
                    tone: Tone::Err,
                    action: AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: format!("Delete remote {name}?"),
                        message: "Remove this saved remote conductor entry and close its tunnel."
                            .to_owned(),
                        detail: None,
                        confirm_label: "Delete".to_owned(),
                        tone: Tone::Err,
                        action: Box::new(AppAction::RemoveRemote(name.clone())),
                    })),
                });
                items
            }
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
            EntityRef::Segment(_) => "file-text",
            EntityRef::LocalWorkspace(_) => "laptop",
            EntityRef::RemoteWorkspace(_) => "server",
        }
    }

    fn inspector_title(&self, snap: &WorkspaceSnapshot) -> String {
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
            EntityRef::Segment(seg) => format!("#{} · {}", seg.chapter_ordinal, seg.line_id),
            EntityRef::LocalWorkspace(_) => "Workspace".to_owned(),
            EntityRef::RemoteWorkspace(n) => format!("Remote · {n}"),
        }
    }

    fn render_details(
        &self,
        snap: &WorkspaceSnapshot,
        player: &PlayerSnapshot,
        dispatch: &Dispatch,
        starting_conductor: bool,
    ) -> AnyElement {
        match self {
            EntityRef::Conductor
            | EntityRef::Segment(_)
            | EntityRef::LocalWorkspace(_)
            | EntityRef::RemoteWorkspace(_) => {
                crate::ui::inspector::conductor::render(snap, dispatch)
            }
            EntityRef::Character(cid) => {
                let ch = snap.characters.iter().find(|c| c.id == *cid);
                crate::ui::inspector::character::render(ch, dispatch)
            }
            EntityRef::Worker(wid) => {
                let worker = snap.workers.iter().find(|w| w.worker_id == *wid);
                let engine = active_engine(snap);
                crate::ui::inspector::worker::render(worker, snap, engine, dispatch)
            }
            EntityRef::SavedWorker(alias) => {
                if let Some(worker) = snap.workers.iter().find(|w| w.alias == *alias) {
                    let engine = active_engine(snap);
                    crate::ui::inspector::worker::render(Some(worker), snap, engine, dispatch)
                } else {
                    let saved = snap
                        .configured_workers
                        .iter()
                        .find(|cw| cw.alias == *alias);
                    let visual = snap.worker_states.get(alias).copied();
                    crate::ui::inspector::worker::render_saved(saved, visual, dispatch)
                }
            }
            EntityRef::Chapter(ord) => {
                let ch = snap.chapters.iter().find(|c| c.ordinal == *ord);
                crate::ui::inspector::chapter::render(snap, ch, player, dispatch, starting_conductor)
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
