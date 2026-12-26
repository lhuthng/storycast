//! Settings view: Store directory, R2 registry endpoint, editor, binary status.

use crate::app_config::AppConfig;
use crate::launcher;
use crate::theme;
use crate::ui::widgets::{badge, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_settings(
    cfg: &AppConfig,
    on_cycle_editor: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_toggle_keep_awake: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_change_store: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_reveal_store: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_clear_cache: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let resolved = cfg.resolved_config();
    let bm_path = launcher::find_bm_binary(&cfg.store_dir);
    let cache_bytes = launcher::dir_size_bytes(&cfg.store_dir.join("cache"));

    div()
        .id("settings-scroll")
        .flex_1()
        .min_h_0()
        .h_full()
        .overflow_y_scroll()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .text_size(px(16.0))
                .text_color(theme::text_primary())
                .child("Settings"),
        )
        .child(section_title("SHARED STORE & ENDPOINTS"))
        .child(setting_row(
            "Shared Resource Root (Store)",
            &cfg.store_dir.display().to_string(),
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(badge("STORYCAST_HOME", theme::accent()))
                .child(
                    div()
                        .id("settings-change-store")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .hover(|s| s.bg(theme::bg_hover()))
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(on_change_store)
                        .child("Change…"),
                )
                .child(
                    div()
                        .id("settings-reveal-store")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(on_reveal_store)
                        .child("Reveal"),
                ),
        ))
        .child(setting_row(
            "Registry URL (R2)",
            &resolved.registry_url,
            badge("Read-only v1", theme::status_ok()),
        ))
        .child(setting_row(
            "Release Repository",
            &resolved.release_repo,
            badge("GitHub", theme::status_idle()),
        ))
        .child(setting_row(
            "Core Binary (bm)",
            bm_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Not found — check ~/.storycast/bin or PATH".to_owned())
                .as_str(),
            if bm_path.is_some() {
                badge("Found", theme::status_ok())
            } else {
                badge("Missing", theme::status_warn())
            },
        ))
        .child(setting_row(
            "Preview Cache",
            &launcher::format_bytes(cache_bytes),
            div()
                .id("settings-clear-cache")
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border_strong())
                .text_size(px(11.0))
                .text_color(theme::text_primary())
                .cursor_pointer()
                .on_click(on_clear_cache)
                .child("Clear Cache"),
        ))
        .child(section_title("DESKTOP PREFERENCES"))
        .child(
            panel_card()
                .p(px(14.0))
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
                                .text_size(px(13.0))
                                .text_color(theme::text_primary())
                                .child("Script Editor"),
                        ),
                )
                .child(
                    div()
                        .id("settings-editor-toggle")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .text_size(px(12.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(on_cycle_editor)
                        .child(cfg.editor.label().to_owned()),
                ),
        )
        .child(
            panel_card()
                .p(px(14.0))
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
                                .text_size(px(13.0))
                                .text_color(theme::text_primary())
                                .child("Keep Awake"),
                        ),
                )
                .child(
                    div()
                        .id("settings-keep-awake")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(if cfg.keep_awake {
                            theme::status_ok()
                        } else {
                            theme::bg_elevated()
                        })
                        .border_1()
                        .border_color(if cfg.keep_awake {
                            theme::status_ok()
                        } else {
                            theme::border()
                        })
                        .text_size(px(12.0))
                        .text_color(if cfg.keep_awake {
                            theme::bg_base()
                        } else {
                            theme::text_secondary()
                        })
                        .cursor_pointer()
                        .on_click(on_toggle_keep_awake)
                        .child(if cfg.keep_awake { "On" } else { "Off" }),
                ),
        )
        .into_any_element()
}

fn setting_row(title: &'static str, value: &str, right: impl IntoElement) -> impl IntoElement {
    panel_card()
        .p(px(14.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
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
                        .child(value.to_owned()),
                ),
        )
        .child(right)
}
