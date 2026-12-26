//! Scripts view: displays the workspace's resolved script packages & local files.

use crate::app_config::ExternalEditor;
use crate::client::ScriptEntry;
use crate::icons::icon_colored;
use crate::theme;
use crate::ui::widgets::{chip, empty_state};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_scripts(
    scripts: &[ScriptEntry],
    editor: &ExternalEditor,
    on_open_editor: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let editor_icon = match editor {
        ExternalEditor::Zed => "zed",
        ExternalEditor::VsCode => "vscode",
        ExternalEditor::Custom(_) => "external-link",
    };

    let body: AnyElement = if scripts.is_empty() {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(empty_state("code", "No scripts loaded"))
            .into_any_element()
    } else {
        let mut list = div()
            .id("scripts-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for item in scripts {
            list = list.child(
                div()
                    .h(px(40.0))
                    .px(px(6.0))
                    .border_b_1()
                    .border_color(theme::border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.0))
                            .text_color(theme::text_primary())
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(chip(item.version.clone()))
                            .child(chip(item.layer.clone())),
                    ),
            );
        }
        list.into_any_element()
    };

    div()
        .flex_1()
        .h_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pb(px(12.0))
                .border_b_1()
                .border_color(theme::border())
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child("Scripts"),
                )
                .child(
                    div()
                        .id("scripts-open-editor")
                        .w(px(32.0))
                        .h(px(32.0))
                        .rounded(px(6.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .hover(|s| s.bg(theme::bg_hover()).border_color(theme::accent()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(on_open_editor)
                        .child(icon_colored(editor_icon, 16.0, theme::text_primary())),
                ),
        )
        .child(body)
        .into_any_element()
}
