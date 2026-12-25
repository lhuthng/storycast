//! Shared Antigravity-inspired obsidian UI primitives.

use crate::icons::icon;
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
