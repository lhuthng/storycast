//! Exclusive floating overlays: clamped `Actionable` context menu, command palette, and quit modal.

use crate::app_config::AppConfig;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{Actionable, EntityRef};
use crate::icons::icon_colored;
use crate::state::{WorkerVisualState, WorkspaceSnapshot};
use crate::theme;
use crate::ui::chrome::sidebar_btn;
use crate::ui::widgets::{menu_row, section_title};
use gpui::{div, prelude::*, px, AnyElement, MouseButton, Pixels, Point, Size};

pub fn render_command_palette(dispatch: &Dispatch) -> AnyElement {
    let d_bg = dispatch.clone();
    div()
        .id("palette-backdrop")
        .absolute()
        .inset_0()
        .bg(gpui::rgba(0x00000055))
        .flex()
        .items_start()
        .justify_center()
        .pt(px(64.0))
        .on_mouse_down(MouseButton::Left, move |_, _, app| {
            d_bg.emit(AppAction::CloseOverlay, app);
        })
        .child(
            div()
                .w(px(460.0))
                .p(px(12.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border_strong())
                .rounded(px(10.0))
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                    "Orchestra",
                    false,
                    dispatch,
                    AppAction::SetView(crate::state::CenterView::Fleet),
                ))
                .child(sidebar_btn(
                    "pal-pipeline",
                    "activity",
                    "Chapters",
                    false,
                    dispatch,
                    AppAction::SetView(crate::state::CenterView::Pipeline),
                ))
                .child(sidebar_btn(
                    "pal-cast",
                    "users",
                    "Cast Studio",
                    false,
                    dispatch,
                    AppAction::SetView(crate::state::CenterView::Cast),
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

/// Generic right-click / `...` context menu for any `Actionable` `EntityRef`, clamped inside viewport.
#[allow(clippy::too_many_arguments)]
pub fn render_context_menu(
    target: &EntityRef,
    pos: Point<Pixels>,
    viewport: Size<Pixels>,
    snap: &WorkspaceSnapshot,
    config: &AppConfig,
    active_local: Option<&std::path::Path>,
    active_remote: Option<&str>,
    dispatch: &Dispatch,
) -> AnyElement {
    let entries = target.context_menu(snap, config, active_local, active_remote);
    let menu_w = 196.0_f32;
    let menu_h = 34.0 + (entries.len() as f32) * 30.0;
    let max_x = (f32::from(viewport.width) - menu_w - 8.0).max(8.0);
    let max_y = (f32::from(viewport.height) - menu_h - 8.0).max(8.0);
    let clamped_x = f32::from(pos.x).clamp(8.0, max_x);
    let clamped_y = f32::from(pos.y).clamp(8.0, max_y);

    let mut items = div()
        .w(px(menu_w))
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
                .child(target.menu_title(snap, config)),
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
                .left(px(clamped_x))
                .top(px(clamped_y))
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
        ("Conductor is running", "Close App", true)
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
