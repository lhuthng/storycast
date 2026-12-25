//! Scripts view: hook chain overview with external editor launch.

use crate::app_config::ExternalEditor;
use crate::theme;
use crate::ui::widgets::{badge, chip, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_scripts(
    workspace_dir: Option<&str>,
    editor: &ExternalEditor,
    on_open_editor: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let editor_btn_label = format!("Open in {}", editor.label());
    div()
        .flex_1()
        .h_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .text_color(theme::text_primary())
                                .child("Scripts"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_muted())
                                .child("Core → Adapter → Workspace override chain"),
                        ),
                )
                .child(
                    div()
                        .id("scripts-open-editor")
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(theme::accent())
                        .text_size(px(12.0))
                        .text_color(theme::bg_base())
                        .cursor_pointer()
                        .on_click(on_open_editor)
                        .child(editor_btn_label),
                ),
        )
        .child(section_title("LAYERS"))
        .child(layer_card("Core", "Built-in pipeline scripts", "upstream", theme::status_idle()))
        .child(layer_card("Adapter", "Site/book adapter hooks (manifest.lua)", "store", theme::accent()))
        .child(layer_card(
            "Workspace Overrides",
            workspace_dir.unwrap_or("No workspace selected"),
            "local",
            theme::status_ok(),
        ))
        .into_any_element()
}

fn layer_card(
    title: &'static str,
    subtitle: &str,
    tag: &'static str,
    color: gpui::Rgba,
) -> impl IntoElement {
    panel_card()
        .p(px(14.0))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(theme::text_primary())
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_secondary())
                        .child(subtitle.to_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(chip(tag))
                .child(badge("Active", color)),
        )
}
