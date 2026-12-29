//! Workspace launch/connect gate and immediate loading feedback screen.

use crate::app_config::{RecentWorkspace, RemoteConductor};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::state::ConnectingState;
use crate::theme;
use crate::ui::widgets::{action_btn, badge, chip, panel_card};
use gpui::{div, prelude::*, px, AnyElement};

/// Renders the immediate connecting/preloading state with a cancel action.
pub fn render_connecting_screen(conn: &ConnectingState, dispatch: &Dispatch) -> AnyElement {
    let icon_name = if conn.is_remote { "server" } else { "conductor" };
    let subtitle = if conn.is_remote {
        "Connecting to remote conductor"
    } else {
        "Preparing local workspace"
    };
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            panel_card()
                .w(px(400.0))
                .p(px(24.0))
                .rounded(px(14.0))
                .border_color(theme::border_strong())
                .flex()
                .flex_col()
                .items_center()
                .gap(px(14.0))
                .child(
                    div()
                        .w(px(56.0))
                        .h(px(56.0))
                        .rounded(px(16.0))
                        .bg(theme::bg_elevated())
                        .border_2()
                        .border_color(theme::accent())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_colored(icon_name, 28.0, theme::accent())),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text_primary())
                                .child(conn.label.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_muted())
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border())
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .child(badge("Working", theme::status_warn()))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme::text_secondary())
                                .child(conn.step.clone()),
                        ),
                )
                .child(action_btn(
                    "gate-cancel-connect",
                    "x",
                    "Cancel",
                    Tone::Muted,
                    dispatch,
                    AppAction::CancelConnect,
                )),
        )
        .into_any_element()
}

/// Renders the explicit landing gate for a stopped local workspace (no auto-start on click).
pub fn render_local_gate(
    ws: &RecentWorkspace,
    stale_lock: bool,
    dispatch: &Dispatch,
) -> AnyElement {
    let mut card = panel_card()
        .w(px(440.0))
        .p(px(24.0))
        .rounded(px(14.0))
        .border_color(theme::border_strong())
        .flex()
        .flex_col()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .w(px(56.0))
                .h(px(56.0))
                .rounded(px(16.0))
                .bg(theme::bg_elevated())
                .border_2()
                .border_color(theme::border_strong())
                .flex()
                .items_center()
                .justify_center()
                .child(icon_colored("laptop", 26.0, theme::text_primary())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(ws.title.clone()),
                )
                .child(
                    div()
                        .max_w(px(380.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(ws.dir.display().to_string()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(chip("Local Workspace"))
                .child(badge(
                    if stale_lock { "Stale lock" } else { "Stopped" },
                    if stale_lock {
                        theme::status_warn()
                    } else {
                        theme::status_idle()
                    },
                )),
        );

    if stale_lock {
        card = card.child(
            div()
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::status_warn())
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child("Previous conductor exited unexpectedly. Starting will clean up the stale lock."),
        );
    }

    card = card.child(
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pt(px(4.0))
            .child(action_btn(
                "gate-local-start",
                "play",
                "Start Conductor",
                Tone::Ok,
                dispatch,
                AppAction::StartConductor,
            ))
            .child(action_btn(
                "gate-local-read",
                "scroll-text",
                "Read Offline",
                Tone::Accent,
                dispatch,
                AppAction::BrowseLocalOffline,
            )),
    );

    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(card)
        .into_any_element()
}

/// Renders the explicit landing gate for a disconnected remote conductor.
pub fn render_remote_gate(
    rc: &RemoteConductor,
    known_offline: bool,
    dispatch: &Dispatch,
) -> AnyElement {
    let endpoint = rc
        .ssh_host
        .as_deref()
        .map(|h| format!("ssh · {h}"))
        .unwrap_or_else(|| rc.url.clone());
    let has_remote_ws = rc
        .remote_workspace
        .as_deref()
        .is_some_and(|w| !w.trim().is_empty());

    let mut actions = div().flex().items_center().gap(px(8.0)).pt(px(4.0)).child(
        action_btn(
            "gate-remote-connect",
            "external-link",
            "Connect",
            Tone::Accent,
            dispatch,
            AppAction::ConnectRemoteNow(rc.name.clone()),
        ),
    );
    if has_remote_ws {
        actions = actions.child(action_btn(
            "gate-remote-start",
            "play",
            "Start Remote",
            Tone::Ok,
            dispatch,
            AppAction::StartRemoteNow(rc.name.clone()),
        ));
    }

    let mut card = panel_card()
        .w(px(440.0))
        .p(px(24.0))
        .rounded(px(14.0))
        .border_color(theme::border_strong())
        .flex()
        .flex_col()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .w(px(56.0))
                .h(px(56.0))
                .rounded(px(16.0))
                .bg(theme::bg_elevated())
                .border_2()
                .border_color(theme::border_strong())
                .flex()
                .items_center()
                .justify_center()
                .child(icon_colored("server", 26.0, theme::accent())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(rc.name.clone()),
                )
                .child(
                    div()
                        .max_w(px(380.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(endpoint),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(chip(if rc.ssh_host.is_some() {
                    "SSH Remote"
                } else {
                    "Direct URL"
                }))
                .child(badge(
                    if known_offline {
                        "Remote Offline"
                    } else {
                        "Not Connected"
                    },
                    if known_offline {
                        theme::status_warn()
                    } else {
                        theme::status_idle()
                    },
                )),
        );

    if let Some(ws_path) = rc.remote_workspace.as_deref().filter(|s| !s.trim().is_empty()) {
        card = card.child(
            div()
                .max_w(px(380.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child(ws_path.to_owned()),
        );
    }

    if known_offline {
        card = card.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child("No conductor is running on this remote host yet."),
        );
    }

    card = card.child(actions);

    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(card)
        .into_any_element()
}
