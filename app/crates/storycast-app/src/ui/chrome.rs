//! Top navigation bar and left workspace sidebar with right-click context menus.

use crate::app_config::{AppConfig, RecentWorkspace, RemoteConductor};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, Tone};
use crate::icons::icon_colored;
use crate::state::{CenterView, ConnectingState, WorkspaceSnapshot};
use crate::theme;
use crate::ui::modal::ConfirmModalSpec;
use crate::ui::widgets::{badge, icon_btn, section_title, status_dot};
use gpui::{div, prelude::*, px, AnyElement, MouseButton, SharedString};

#[allow(clippy::too_many_arguments)]
pub fn render_top_bar(
    active_workspace: Option<&RecentWorkspace>,
    active_remote: Option<&str>,
    snap: &WorkspaceSnapshot,
    connecting: Option<&ConnectingState>,
    view: CenterView,
    sidebar_open: bool,
    inspector_open: bool,
    dispatch: &Dispatch,
) -> AnyElement {
    let ws_label = active_remote
        .map(|n| format!("Remote · {n}"))
        .or_else(|| active_workspace.map(|w| w.title.clone()))
        .unwrap_or_else(|| "No Workspace".to_owned());
    let (status_label, status_color) = if connecting.is_some() {
        ("Connecting…", theme::status_warn())
    } else if snap.is_running() {
        (snap.status_label(), theme::status_ok())
    } else if snap.conductor_online {
        (snap.status_label(), theme::status_warn())
    } else {
        (snap.status_label(), theme::status_idle())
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
        let active = view == v;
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
                .on_click(dispatch.on_click(AppAction::SetView(v)))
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

    let is_running = snap.is_running();
    let is_paused = snap.conductor_online && snap.run_state == "paused";
    let stop_confirm = AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
        title: "Stop active pipeline run?".to_owned(),
        message: "In-flight jobs will be cancelled and the pipeline will stop.".to_owned(),
        detail: None,
        confirm_label: "Stop Run".to_owned(),
        tone: Tone::Err,
        action: Box::new(AppAction::StopRun),
    }));

    let mut right_bar = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(6.0));
    if snap.conductor_online {
        if is_running {
            right_bar = right_bar
                .child(icon_btn(
                    "top-pause",
                    "pause",
                    26.0,
                    Tone::Warn,
                    dispatch,
                    AppAction::PauseRun,
                ))
                .child(icon_btn(
                    "top-stop",
                    "stop",
                    26.0,
                    Tone::Err,
                    dispatch,
                    stop_confirm,
                ));
        } else {
            right_bar = right_bar.child(icon_btn(
                "top-play",
                "play",
                26.0,
                Tone::Ok,
                dispatch,
                AppAction::ResumeRun,
            ));
            if is_paused {
                right_bar = right_bar.child(icon_btn(
                    "top-stop",
                    "stop",
                    26.0,
                    Tone::Err,
                    dispatch,
                    stop_confirm,
                ));
            }
        }
    }
    right_bar = right_bar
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
                .on_click(dispatch.on_click(AppAction::OpenCommandPalette))
                .child(icon_colored("search", 12.0, theme::text_muted()))
                .child("⌘K"),
        )
        .child(badge(status_label, status_color))
        .child(
            div()
                .id("toggle-inspector")
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(if inspector_open {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::ToggleInspector))
                .child(icon_colored(
                    "panel-right",
                    15.0,
                    if inspector_open {
                        theme::text_primary()
                    } else {
                        theme::text_muted()
                    },
                )),
        );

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
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_start()
                .gap(px(8.0))
                .overflow_hidden()
                .child(
                    div()
                        .id("toggle-sidebar")
                        .w(px(28.0))
                        .h(px(28.0))
                        .flex_shrink_0()
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(if sidebar_open {
                            theme::text_primary()
                        } else {
                            theme::text_muted()
                        })
                        .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ToggleSidebar))
                        .child(icon_colored(
                            "panel-left",
                            15.0,
                            if sidebar_open {
                                theme::text_primary()
                            } else {
                                theme::text_muted()
                            },
                        )),
                )
                .child(status_dot(theme::accent()))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child("Storycast"),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(format!("/ {ws_label}")),
                ),
        )
        .child(div().flex_shrink_0().child(switcher))
        .child(right_bar)
        .into_any_element()
}

pub fn render_sidebar(
    config: &AppConfig,
    active_workspace: Option<&RecentWorkspace>,
    active_remote: Option<&str>,
    snap: &WorkspaceSnapshot,
    connecting: Option<&ConnectingState>,
    view: CenterView,
    dispatch: &Dispatch,
) -> AnyElement {
    let mut ws_list = div().flex().flex_col().gap(px(4.0));
    if config.recent_workspaces.is_empty() {
        ws_list = ws_list.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No recent workspaces"),
        );
    } else {
        for (idx, ws) in config.recent_workspaces.iter().enumerate() {
            let selected = active_workspace
                .is_some_and(|a| a.descriptor_path == ws.descriptor_path);
            let is_connecting = connecting.is_some_and(|c| {
                !c.is_remote && c.target_key == ws.descriptor_path.display().to_string()
            });
            let dot_col = if is_connecting {
                theme::status_warn()
            } else if selected && snap.is_running() {
                theme::status_ok()
            } else if selected && snap.conductor_online {
                theme::accent()
            } else {
                theme::status_idle()
            };
            let d_ctx = dispatch.clone();
            let ctx_path = ws.descriptor_path.clone();
            let mut row = div()
                .id(SharedString::from(format!("ws-{idx}-{}", ws.name)))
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
                .hover(|s| s.bg(theme::bg_elevated()))
                .cursor_pointer()
                .on_click(
                    dispatch.on_click(AppAction::SelectRecentWorkspace(
                        ws.descriptor_path.clone(),
                    )),
                )
                .on_mouse_down(MouseButton::Right, move |ev, _, app| {
                    d_ctx.emit(
                        AppAction::OpenContextMenu {
                            target: EntityRef::LocalWorkspace(ctx_path.clone()),
                            pos: ev.position,
                        },
                        app,
                    );
                })
                .flex()
                .items_center()
                .gap(px(8.0))
                .overflow_hidden()
                .child(status_dot(dot_col))
                .child(icon_colored("laptop", 12.0, theme::text_muted()))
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
                );
            if is_connecting {
                row = row.child(
                    div()
                        .text_size(px(9.0))
                        .text_color(theme::status_warn())
                        .child("…"),
                );
            }
            ws_list = ws_list.child(row);
        }
    }

    let mut remote_list = div().flex().flex_col().gap(px(4.0));
    if config.remote_conductors.is_empty() {
        remote_list = remote_list.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No remote conductors"),
        );
    } else {
        for rc in &config.remote_conductors {
            let selected = active_remote == Some(rc.name.as_str());
            let is_connecting =
                connecting.is_some_and(|c| c.is_remote && c.target_key == rc.name);
            remote_list =
                remote_list.child(remote_row(rc, selected, is_connecting, snap, dispatch));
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
                            dispatch,
                            AppAction::OpenWorkspaceDialog,
                        ))
                        .child(sidebar_primary_btn(
                            "sb-connect-remote",
                            "external-link",
                            "Connect",
                            dispatch,
                            AppAction::OpenConnectRemote,
                        ))
                        .child(sidebar_btn(
                            "sb-packs",
                            "package",
                            "Packs",
                            view == CenterView::Packs,
                            dispatch,
                            AppAction::SetView(CenterView::Packs),
                        ))
                        .child(sidebar_btn(
                            "sb-refresh",
                            "refresh",
                            "Refresh",
                            false,
                            dispatch,
                            AppAction::RefreshFromLock,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(section_title("WORKSPACES"))
                        .child(ws_list),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(section_title("REMOTE"))
                        .child(remote_list),
                ),
        )
        .child(sidebar_btn(
            "sb-settings",
            "settings",
            "Settings",
            view == CenterView::Settings,
            dispatch,
            AppAction::SetView(CenterView::Settings),
        ))
        .into_any_element()
}

fn remote_row(
    rc: &RemoteConductor,
    selected: bool,
    is_connecting: bool,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> impl IntoElement {
    let dot_color = if is_connecting {
        theme::status_warn()
    } else if selected && snap.conductor_online {
        theme::status_ok()
    } else if selected {
        theme::accent()
    } else {
        theme::status_idle()
    };
    let subtitle = if is_connecting {
        "Connecting…".to_owned()
    } else {
        rc.ssh_host
            .as_ref()
            .map(|host| format!("ssh · {host}"))
            .unwrap_or_else(|| rc.url.clone())
    };
    let d_select = dispatch.clone();
    let select_name = rc.name.clone();
    let d_ctx = dispatch.clone();
    let ctx_name = rc.name.clone();

    div()
        .id(SharedString::from(format!("remote-{}", rc.name)))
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
        .hover(|s| s.bg(theme::bg_elevated()))
        .cursor_pointer()
        .on_click(move |_, _, app| {
            d_select.emit(AppAction::SelectRemoteWorkspace(select_name.clone()), app);
        })
        .on_mouse_down(MouseButton::Right, move |ev, _, app| {
            d_ctx.emit(
                AppAction::OpenContextMenu {
                    target: EntityRef::RemoteWorkspace(ctx_name.clone()),
                    pos: ev.position,
                },
                app,
            );
        })
        .flex()
        .items_center()
        .gap(px(7.0))
        .overflow_hidden()
        .child(status_dot(dot_color))
        .child(icon_colored("server", 12.0, theme::text_muted()))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.0))
                        .text_color(theme::text_primary())
                        .child(rc.name.clone()),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(10.0))
                        .text_color(if is_connecting {
                            theme::status_warn()
                        } else {
                            theme::text_muted()
                        })
                        .child(subtitle),
                ),
        )
}

pub fn sidebar_primary_btn(
    id: &'static str,
    icon_name: &'static str,
    label: &'static str,
    dispatch: &Dispatch,
    action: AppAction,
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
        .on_click(dispatch.on_click(action))
        .child(icon_colored(icon_name, 14.0, theme::text_primary()))
        .child(label)
}

pub fn sidebar_btn(
    id: &'static str,
    icon_name: &'static str,
    label: &'static str,
    active: bool,
    dispatch: &Dispatch,
    action: AppAction,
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
        .on_click(dispatch.on_click(action))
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
