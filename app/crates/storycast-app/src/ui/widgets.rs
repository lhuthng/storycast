//! Shared Antigravity-inspired obsidian UI primitives.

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
        .child(label.into())
}

pub fn section_title(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(11.0))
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
        .child(label.into())
}

pub fn panel_card() -> gpui::Div {
    div()
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border())
        .rounded(px(8.0))
}

pub fn empty_state(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(32.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border())
        .rounded(px(10.0))
        .child(
            div()
                .text_size(px(15.0))
                .text_color(theme::text_primary())
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_secondary())
                .child(subtitle.into()),
        )
}
