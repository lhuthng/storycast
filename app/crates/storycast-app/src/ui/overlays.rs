//! Exclusive floating overlays: generic `Actionable` context menu, command palette,
//! smart quit modal, and bottom status banner.

use crate::actions::StatusTone;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{Actionable, EntityRef};
use crate::icons::icon_colored;
use crate::launcher;
use crate::state::{CenterView, WorkerVisualState, WorkspaceSnapshot};
use crate::theme;
use crate::ui::chrome::sidebar_btn;
use crate::ui::widgets::{menu_row, section_title, status_dot};
use gpui::{div, prelude::*, px, AnyElement, MouseButton, Pixels, Point};

pub fn render_status_bar(
    msg: &str,
    tone: StatusTone,
    pulse_on: bool,
    dispatch: &Dispatch,
) -> AnyElement {
    let (tone_color, bg_tint) = match tone {
        StatusTone::Error => (theme::status_err(), gpui::rgb(0x2a1414)),
        StatusTone::Working => (theme::status_warn(), gpui::rgb(0x261f10)),
        StatusTone::Ok => (theme::status_ok(), gpui::rgb(0x11241b)),
        StatusTone::Info => (theme::accent(), theme::bg_elevated()),
    };
    let first_line = msg.lines().next().unwrap_or(msg).to_owned();
    let full_msg = msg.to_owned();
    let dot_alpha = if tone == StatusTone::Working && !pulse_on {
        theme::text_muted()
    } else {
        tone_color
    };
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .px(px(14.0))
        .py(px(7.0))
        .bg(bg_tint)
        .border_t_1()
        .border_color(tone_color)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(status_dot(dot_alpha))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.0))
                        .text_color(tone_color)
                        .child(first_line),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id("status-copy")
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::border_strong())
                        .hover(|s| s.bg(theme::bg_hover()))
                        .text_size(px(10.0))
                        .text_color(theme::text_secondary())
                        .cursor_pointer()
                        .on_click(move |_, _, _| {
                            let _ = launcher::copy_to_clipboard(&full_msg);
                        })
                        .child("Copy"),
                )
                .child(
                    div()
                        .id("status-dismiss")
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::DismissStatus))
                        .child(icon_colored("x", 12.0, theme::text_muted())),
                ),
        )
        .into_any_element()
}

pub fn render_command_palette(dispatch: &Dispatch) -> AnyElement {
    div()
        .absolute()
        .top(px(64.0))
        .left_0()
        .right_0()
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
                    dispatch,
                    AppAction::OpenWorkspaceDialog,
                ))
                .child(sidebar_btn(
                    "pal-fleet",
                    "network",
                    "Fleet",
                    false,
                    dispatch,
                    AppAction::SetView(CenterView::Fleet),
                ))
                .child(sidebar_btn(
                    "pal-pipeline",
                    "activity",
                    "Chapters",
                    false,
                    dispatch,
                    AppAction::SetView(CenterView::Pipeline),
                ))
                .child(sidebar_btn(
                    "pal-cast",
                    "users",
                    "Cast Studio",
                    false,
                    dispatch,
                    AppAction::SetView(CenterView::Cast),
                ))
                .child(sidebar_btn(
                    "pal-close",
                    "x",
                    "Close",
                    false,
                    dispatch,
                    AppAction::CloseOverlay,
                )),
        )
        .into_any_element()
}

/// Generic right-click context menu for any `Actionable` `EntityRef`.
pub fn render_context_menu(
    target: &EntityRef,
    pos: Point<Pixels>,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let entries = target.context_menu(snap);
    let mut items = div()
        .w(px(184.0))
        .p(px(5.0))
        .rounded(px(8.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::border_strong())
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(theme::border())
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(target.menu_title(snap)),
        );

    for item in entries {
        items = items.child(menu_row(
            item.id,
            item.icon,
            item.label,
            item.tone,
            dispatch,
            item.action,
        ));
    }

    let d_left = dispatch.clone();
    let d_right = dispatch.clone();
    div()
        .id("ctx-backdrop")
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, move |_, _, app| {
            d_left.emit(AppAction::CloseOverlay, app);
        })
        .on_mouse_down(MouseButton::Right, move |_, _, app| {
            d_right.emit(AppAction::CloseOverlay, app);
        })
        .child(
            div()
                .absolute()
                .left(pos.x)
                .top(pos.y)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(items),
        )
        .into_any_element()
}

pub fn render_quit_modal(snap: &WorkspaceSnapshot, dispatch: &Dispatch) -> AnyElement {
    let is_running = snap.is_running();
    let is_provisioning = snap
        .worker_states
        .values()
        .any(|s| *s == WorkerVisualState::Provisioning);
    let (title, keep_label, show_stop) = if is_running {
        ("Tasks are running", "Keep Running & Close", true)
    } else if is_provisioning {
        ("Provisioning in progress", "Keep Running & Close", false)
    } else {
        ("Inductor is running", "Close App", true)
    };
    let mut btn_row = div()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(
            div()
                .id("quit-cancel")
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border())
                .hover(|s| s.bg(theme::bg_hover()))
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::CloseOverlay))
                .child("Cancel"),
        )
        .child(
            div()
                .id("quit-keep")
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border_strong())
                .hover(|s| s.bg(theme::bg_hover()))
                .text_size(px(11.0))
                .text_color(theme::text_primary())
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::QuitKeepRunning))
                .child(keep_label),
        );
    if show_stop {
        btn_row = btn_row.child(
            div()
                .id("quit-stop-all")
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::status_err())
                .hover(|s| s.opacity(0.9))
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::bg_base())
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::QuitStopAll))
                .child("Stop & Quit"),
        );
    }
    div()
        .id("quit-backdrop")
        .absolute()
        .inset_0()
        .bg(gpui::rgba(0x00000099))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w(px(360.0))
                .p(px(18.0))
                .rounded(px(12.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border_strong())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon_colored(
                            "power",
                            15.0,
                            if is_running {
                                theme::status_warn()
                            } else {
                                theme::accent()
                            },
                        ))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text_primary())
                                .child(title),
                        ),
                )
                .child(btn_row),
        )
        .into_any_element()
}
