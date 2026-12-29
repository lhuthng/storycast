//! Reusable centered modal window shell and common destructive-action confirmation popup.

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, MouseButton, SharedString};

/// Shared specification for confirming any destructive or high-impact action.
#[derive(Debug, Clone)]
pub struct ConfirmModalSpec {
    pub title: String,
    pub message: String,
    pub detail: Option<String>,
    pub confirm_label: String,
    pub tone: Tone,
    pub action: Box<AppAction>,
}

/// Reusable modal container with backdrop click-to-dismiss, header, scrollable body, and footer.
#[allow(clippy::too_many_arguments)]
pub fn modal_shell(
    id: &'static str,
    width: f32,
    max_height: f32,
    header_icon: &'static str,
    icon_tone: Tone,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    body: AnyElement,
    footer: Option<AnyElement>,
    dispatch: &Dispatch,
) -> AnyElement {
    let d_backdrop = dispatch.clone();
    let mut header_left = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(9.0))
        .child(
            div()
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(8.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border_strong())
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(icon_colored(header_icon, 15.0, icon_tone.color())),
        );
    let mut title_col = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(14.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_primary())
                .child(title.into()),
        );
    if let Some(sub) = subtitle {
        title_col = title_col.child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child(sub),
        );
    }
    header_left = header_left.child(title_col);

    let header = div()
        .flex_shrink_0()
        .px(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(header_left)
        .child(
            div()
                .id(SharedString::from(format!("{id}-close")))
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(6.0))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(theme::bg_hover()))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::CloseOverlay))
                .child(icon_colored("x", 13.0, theme::text_muted())),
        );

    let mut card = div()
        .w(px(width))
        .max_w(px(960.0))
        .max_h(px(max_height))
        .rounded(px(12.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border_strong())
        .shadow_lg()
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(
            div()
                .id(SharedString::from(format!("{id}-body")))
                .flex_1()
                .min_h_0()
                .p(px(16.0))
                .overflow_y_scroll()
                .child(body),
        );

    if let Some(foot) = footer {
        card = card.child(
            div()
                .flex_shrink_0()
                .px(px(16.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(theme::border())
                .bg(theme::bg_base())
                .child(foot),
        );
    }

    div()
        .id(SharedString::from(format!("{id}-backdrop")))
        .absolute()
        .inset_0()
        .bg(gpui::rgba(0x00000099))
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .on_mouse_down(MouseButton::Left, move |_, _, app| {
            d_backdrop.emit(AppAction::CloseOverlay, app);
        })
        .child(card)
        .into_any_element()
}

/// Common confirmation popup for every destructive action in the app.
pub fn render_confirm_modal(spec: &ConfirmModalSpec, dispatch: &Dispatch) -> AnyElement {
    let tone_col = spec.tone.color();
    let d_confirm = dispatch.clone();
    let action = (*spec.action).clone();

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_secondary())
                .child(spec.message.clone()),
        );
    if let Some(detail) = &spec.detail {
        body = body.child(
            div()
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border())
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child(detail.clone()),
        );
    }

    let footer = div()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(
            div()
                .id("confirm-cancel")
                .px(px(11.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border_strong())
                .hover(|s| s.bg(theme::bg_hover()))
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::CloseOverlay))
                .child("Cancel"),
        )
        .child(
            div()
                .id("confirm-ok")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(tone_col)
                .hover(|s| s.opacity(0.9))
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::bg_base())
                .cursor_pointer()
                .on_click(move |_, _, app| {
                    d_confirm.emit(AppAction::CloseOverlay, app);
                    d_confirm.emit(action.clone(), app);
                })
                .child(spec.confirm_label.clone()),
        )
        .into_any_element();

    modal_shell(
        "confirm-modal",
        400.0,
        360.0,
        "alert-triangle",
        spec.tone,
        spec.title.clone(),
        None,
        body.into_any_element(),
        Some(footer),
        dispatch,
    )
}
