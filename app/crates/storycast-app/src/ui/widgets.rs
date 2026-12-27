//! Shared Antigravity-inspired obsidian UI primitives.

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::{icon, icon_colored};
use crate::theme;
use gpui::{div, prelude::*, px, Rgba, SharedString};

pub fn status_dot(color: Rgba) -> impl IntoElement {
    div()
        .w(px(7.0))
        .h(px(7.0))
        .rounded_full()
        .bg(color)
        .flex_shrink_0()
}

pub fn badge(label: impl Into<SharedString>, color: Rgba) -> impl IntoElement {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(color)
        .text_size(px(10.0))
        .text_color(color)
        .flex_shrink_0()
        .child(label.into())
}

pub fn section_title(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(10.0))
        .text_color(theme::text_muted())
        .child(label.into())
}

/// Dismissible global error banner shown above the center pane.
pub fn error_banner(message: impl Into<SharedString>, dispatch: &Dispatch) -> gpui::Div {
    div()
        .flex_shrink_0()
        .w_full()
        .px(px(12.0))
        .py(px(6.0))
        .bg(gpui::rgb(0x241416))
        .border_b_1()
        .border_color(gpui::rgb(0x5c262a))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.0))
                .text_color(theme::status_err())
                .child(message.into()),
        )
        .child(
            div()
                .id("dismiss-error-banner")
                .flex_shrink_0()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(theme::border_strong())
                .text_size(px(10.0))
                .text_color(theme::text_secondary())
                .cursor_pointer()
                .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                .on_click(dispatch.on_click(AppAction::DismissError))
                .child("Dismiss"),
        )
}

pub fn chip(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::border())
        .text_size(px(10.0))
        .text_color(theme::text_secondary())
        .flex_shrink_0()
        .child(label.into())
}

pub fn panel_card() -> gpui::Div {
    div()
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border())
        .rounded(px(8.0))
}

pub fn empty_state(icon_name: &'static str, title: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .p(px(28.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border())
        .rounded(px(10.0))
        .child(
            div()
                .w(px(36.0))
                .h(px(36.0))
                .rounded_full()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::text_muted())
                .child(icon(icon_name, 16.0)),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(theme::text_secondary())
                .child(title.into()),
        )
}

/// Compact warning card shown when `bm` is missing on the active target.
pub fn bm_missing_card(
    id: &'static str,
    msg: &str,
    downloading: bool,
    dispatch: &Dispatch,
) -> gpui::Div {
    let mut card = panel_card()
        .p(px(10.0))
        .border_color(theme::status_warn())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(badge("bm missing", theme::status_warn()))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(msg.to_owned()),
        );
    if downloading {
        card = card.child(
            div()
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border_strong())
                .text_size(px(11.0))
                .text_color(theme::status_warn())
                .child("Downloading…"),
        );
    } else {
        card = card.child(action_btn(
            id,
            "package",
            "Download bm",
            Tone::Accent,
            dispatch,
            AppAction::DownloadBm,
        ));
    }
    card
}

/// Compact bordered button with icon + label wired to `Dispatch`.
pub fn action_btn(
    id: impl Into<SharedString>,
    ico: &'static str,
    label: impl Into<SharedString>,
    tone: Tone,
    dispatch: &Dispatch,
    action: AppAction,
) -> impl IntoElement {
    let col = tone.color();
    div()
        .id(id.into())
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(5.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::border_strong())
        .hover(move |s| s.bg(theme::bg_hover()).border_color(col))
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(11.0))
        .text_color(col)
        .cursor_pointer()
        .on_click(dispatch.on_click(action))
        .child(icon_colored(ico, 12.0, col))
        .child(label.into())
}

/// Compact square icon-only button wired to `Dispatch`.
pub fn icon_btn(
    id: impl Into<SharedString>,
    ico: &'static str,
    size: f32,
    tone: Tone,
    dispatch: &Dispatch,
    action: AppAction,
) -> impl IntoElement {
    let col = tone.color();
    div()
        .id(id.into())
        .w(px(size))
        .h(px(size))
        .rounded(px(5.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::border())
        .hover(move |s| s.bg(theme::bg_hover()).border_color(col))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_click(dispatch.on_click(action))
        .child(icon_colored(ico, (size * 0.5).clamp(11.0, 15.0), col))
}

/// Single clickable row inside a right-click context menu.
pub fn menu_row(
    id: &'static str,
    ico: &'static str,
    label: &'static str,
    tone: Tone,
    dispatch: &Dispatch,
    action: AppAction,
) -> impl IntoElement {
    let col = tone.color();
    let d = dispatch.clone();
    div()
        .id(id)
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(5.0))
        .hover(|s| s.bg(theme::bg_hover()))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(11.0))
        .text_color(col)
        .cursor_pointer()
        .on_click(move |_, _, app| {
            d.emit(AppAction::CloseOverlay, app);
            d.emit(action.clone(), app);
        })
        .child(icon_colored(ico, 13.0, col))
        .child(label)
}
