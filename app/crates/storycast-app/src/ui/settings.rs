//! Settings view: workspace range and crawl-ahead, store endpoints, editor, binary status.

use crate::app_config::AppConfig;
use crate::launcher;
use crate::theme;
use crate::ui::widgets::{badge, panel_card, section_title};
use gpui::{
    div, prelude::*, px, AnyElement, ClickEvent, FocusHandle, KeyDownEvent, Window,
};
use serde_json::Value;
use std::rc::Rc;

/// Editable field of workspace settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceField {
    First,
    Last,
    MaxAhead,
}

/// Inline buffers for the workspace range and crawl-ahead fields.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceSettingsForm {
    pub first: String,
    pub last: String,
    pub max_ahead: String,
    pub field: Option<WorkspaceField>,
    pub dirty: bool,
}

impl WorkspaceSettingsForm {
    pub fn active_mut(&mut self) -> Option<&mut String> {
        match self.field? {
            WorkspaceField::First => Some(&mut self.first),
            WorkspaceField::Last => Some(&mut self.last),
            WorkspaceField::MaxAhead => Some(&mut self.max_ahead),
        }
    }

    pub fn next_field(&mut self) {
        self.field = Some(match self.field {
            Some(WorkspaceField::First) => WorkspaceField::Last,
            Some(WorkspaceField::Last) => WorkspaceField::MaxAhead,
            _ => WorkspaceField::First,
        });
    }

    pub fn sync(&mut self, settings: &Value) {
        let text = |path: &str| {
            let pointer = format!("/{}", path.replace('.', "/"));
            match settings.pointer(&pointer) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(value)) => value.clone(),
                Some(other) => other.to_string(),
            }
        };
        self.first = text("range.first");
        self.last = text("range.last");
        self.max_ahead = text("crawl.max_ahead");
        self.dirty = false;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_settings(
    cfg: &AppConfig,
    ws_form: &WorkspaceSettingsForm,
    has_workspace: bool,
    ws_online: bool,
    focus: &FocusHandle,
    on_field: impl Fn(WorkspaceField, &mut Window, &mut gpui::App) + 'static,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut gpui::App) + 'static,
    on_save: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_cycle_editor: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_toggle_keep_awake: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_change_store: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_reveal_store: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_clear_cache: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let resolved = cfg.resolved_config();
    let bm_path = launcher::find_bm_binary(&cfg.store_dir);
    let cache_bytes = launcher::dir_size_bytes(&cfg.store_dir.join("cache"));
    let on_field = Rc::new(on_field);

    let mut root = div()
        .id("settings-scroll")
        .flex_1()
        .min_h_0()
        .h_full()
        .overflow_y_scroll()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .track_focus(focus)
        .on_key_down(on_key)
        .child(
            div()
                .text_size(px(16.0))
                .text_color(theme::text_primary())
                .child("Settings"),
        );

    if has_workspace {
        let field_cb = |field: WorkspaceField| {
            let f = Rc::clone(&on_field);
            move |_: &ClickEvent, window: &mut Window, app: &mut gpui::App| {
                f(field, window, app)
            }
        };
        root = root
            .child(section_title("WORKSPACE SETTINGS"))
            .child(
                panel_card()
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(10.0))
                            .child(workspace_field(
                                "ws-range-first",
                                "First chapter",
                                "1",
                                &ws_form.first,
                                ws_form.field == Some(WorkspaceField::First),
                                field_cb(WorkspaceField::First),
                            ))
                            .child(workspace_field(
                                "ws-range-last",
                                "Last chapter",
                                "End",
                                &ws_form.last,
                                ws_form.field == Some(WorkspaceField::Last),
                                field_cb(WorkspaceField::Last),
                            ))
                            .child(workspace_field(
                                "ws-crawl-ahead",
                                "Crawl ahead limit",
                                "5",
                                &ws_form.max_ahead,
                                ws_form.field == Some(WorkspaceField::MaxAhead),
                                field_cb(WorkspaceField::MaxAhead),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme::text_muted())
                                    .child(if ws_online {
                                        "0 = unlimited · saved to settings.json"
                                    } else {
                                        "Conductor offline"
                                    }),
                            )
                            .child(
                                div()
                                    .id("ws-settings-save")
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(if ws_online {
                                        theme::accent()
                                    } else {
                                        theme::bg_elevated()
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if ws_online {
                                        theme::bg_base()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .cursor_pointer()
                                    .on_click(on_save)
                                    .child("Save"),
                            ),
                    ),
            );
    }

    root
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

fn workspace_field(
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    value: &str,
    focused: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let display = if value.is_empty() {
        if focused {
            "|".to_owned()
        } else {
            placeholder.to_owned()
        }
    } else if focused {
        format!("{value}|")
    } else {
        value.to_owned()
    };
    let color = if value.is_empty() && !focused {
        theme::text_muted()
    } else {
        theme::text_primary()
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(label),
        )
        .child(
            div()
                .id(id)
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(theme::bg_base())
                .border_1()
                .border_color(if focused {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .flex()
                .items_center()
                .overflow_hidden()
                .text_size(px(12.0))
                .text_color(color)
                .cursor_text()
                .on_click(on_click)
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(display),
                ),
        )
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
