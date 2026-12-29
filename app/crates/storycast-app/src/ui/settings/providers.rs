//! Providers tab: list, add/edit, test, model search, health flags, delete.

mod panels;
use panels::{model_search_ui, provider_card, test_result_panel};
use super::*;
use crate::client::{ProviderInfo, ProviderTestResult};
use crate::dispatch::AppAction;
use crate::theme;
use crate::ui::widgets::{badge, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn health_state(provider: &ProviderInfo) -> (String, gpui::Rgba) {
    if !provider.enabled || provider.health.disabled {
        return ("Disabled (manual)".to_owned(), theme::status_idle());
    }
    let now = now_ms();
    let key = &provider.health.key;
    match key.state.as_str() {
        "invalid" => return ("Key invalid".to_owned(), theme::status_err()),
        "quota" => return ("Quota exhausted".to_owned(), theme::status_err()),
        "cooling" => {
            if let Some(until) = key.until_ms.filter(|until| *until > now) {
                let left = until.saturating_sub(now) / 1000;
                return (format!("Cooling {left}s"), theme::status_warn());
            }
        }
        "breaker" if key.until_ms.is_none_or(|until| until > now) => {
            return ("Endpoint down".to_owned(), theme::status_err());
        }
        _ => {}
    }
    if let Some((name, _)) = provider
        .health
        .models
        .iter()
        .find(|(_, model)| model.state == "unavailable")
    {
        return (format!("Model unavailable ({name})"), theme::status_err());
    }
    if provider.health.models.iter().any(|(_, model)| {
        model.state == "cooling" && model.until_ms.is_none_or(|until| until > now)
    }) {
        return ("Model cooling".to_owned(), theme::status_warn());
    }
    ("Active".to_owned(), theme::status_ok())
}

fn flagged_models(provider: &ProviderInfo) -> Vec<(String, String)> {
    let now = now_ms();
    provider
        .health
        .models
        .iter()
        .filter_map(|(name, model)| match model.state.as_str() {
            "unavailable" => Some((name.clone(), "unavailable".to_owned())),
            "cooling" if model.until_ms.is_none_or(|until| until > now) => {
                Some((name.clone(), "cooling".to_owned()))
            }
            _ => None,
        })
        .collect()
}

fn button(
    id: String,
    label: impl Into<String>,
    action: AppAction,
    dispatch: &crate::dispatch::Dispatch,
) -> impl IntoElement {
    div()
        .id(gpui::SharedString::from(id))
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
        .on_click(dispatch.on_click(action))
        .child(label.into())
}

fn text_field(
    id: &str,
    label: &str,
    value: &str,
    placeholder: &str,
    focused: bool,
    action: AppAction,
    dispatch: &crate::dispatch::Dispatch,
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
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_secondary())
                .child(label.to_owned()),
        )
        .child(
            div()
                .id(gpui::SharedString::from(id.to_owned()))
                .h(px(30.0))
                .px(px(9.0))
                .rounded(px(6.0))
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
                .on_click(dispatch.on_click(action))
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(display),
                ),
        )
}

pub(super) fn render(props: &SettingsProps<'_>) -> AnyElement {
    let dispatch = props.dispatch.clone();
    let mut root = div().flex().flex_col().gap(px(12.0));
    root = root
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
                        .child(section_title("LLM PROVIDERS"))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_muted())
                                .child("Shared across all workspaces on this conductor store. Keys are never shown or stored by the app."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(button(
                            "providers-refresh".to_owned(),
                            if props.providers_loading { "Loading…" } else { "Refresh" },
                            AppAction::RefreshProviders,
                            &dispatch,
                        ))
                        .child(button(
                            "providers-add".to_owned(),
                            "Add provider",
                            AppAction::OpenProviderForm(None),
                            &dispatch,
                        )),
                ),
        );

    if let Some(form) = props.provider_form {
        let editing = form.editing.is_some();
        let is_focused = |field: ProviderField| {
            props.settings_input == Some(SettingsInput::ProviderField) && form.field == Some(field)
        };
        let mut kind_row = div().flex().items_center().gap(px(5.0));
        for kind in ["openai", "gemini", "ollama"] {
            let active = form.kind == kind;
            kind_row = kind_row.child(
                div()
                    .id(gpui::SharedString::from(format!("provider-kind-{kind}")))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(if active {
                        theme::accent()
                    } else {
                        theme::bg_elevated()
                    })
                    .text_size(px(11.0))
                    .text_color(if active {
                        theme::bg_base()
                    } else {
                        theme::text_secondary()
                    })
                    .cursor_pointer()
                    .on_click(dispatch.on_click(AppAction::ProviderSetKind(kind.to_owned())))
                    .child(kind),
            );
        }
        let existing_hint = form
            .editing
            .as_ref()
            .and_then(|id| props.providers.iter().find(|provider| &provider.id == id))
            .and_then(|provider| provider.key_hint.clone());
        let key_placeholder = if editing {
            existing_hint
                .map(|hint| format!("unchanged ({hint})"))
                .unwrap_or_else(|| "unchanged (leave blank)".to_owned())
        } else {
            "paste a new key".to_owned()
        };
        let key_display = if form.api_key.is_empty() {
            String::new()
        } else {
            "•".repeat(form.api_key.chars().count().min(24))
        };
        let key_field = text_field(
            "provider-field-api-key",
            "API Key",
            &key_display,
            &key_placeholder,
            is_focused(ProviderField::ApiKey),
            AppAction::ProviderFormField(ProviderField::ApiKey),
            &dispatch,
        );
        let search_el: AnyElement = match &form.model_search {
            Some(search) => model_search_ui(
                search,
                props.settings_input == Some(SettingsInput::ProviderModelQuery),
                &dispatch,
            ),
            None => div().into_any_element(),
        };
        root = root.child(
            panel_card()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(9.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(theme::text_primary())
                        .child(if editing {
                            format!("Edit provider {}", form.id)
                        } else {
                            "Add provider".to_owned()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.0))
                        .child(if editing {
                            div().flex().flex_col().gap(px(3.0)).child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme::text_secondary())
                                    .child("Provider ID"),
                            ).child(
                                div()
                                    .h(px(30.0))
                                    .px(px(9.0))
                                    .rounded(px(6.0))
                                    .bg(theme::bg_base())
                                    .border_1()
                                    .border_color(theme::border())
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.0))
                                    .text_color(theme::text_secondary())
                                    .child(form.id.clone()),
                            ).into_any_element()
                        } else {
                            text_field(
                                "provider-field-id",
                                "Provider ID",
                                &form.id,
                                "openrouter",
                                is_focused(ProviderField::Id),
                                AppAction::ProviderFormField(ProviderField::Id),
                                &dispatch,
                            )
                            .into_any_element()
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme::text_secondary())
                                        .child("Kind"),
                                )
                                .child(kind_row),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.0))
                        .child(text_field(
                            "provider-field-base",
                            "Base URL",
                            &form.base_url,
                            "https://api.provider.com/v1",
                            is_focused(ProviderField::BaseUrl),
                            AppAction::ProviderFormField(ProviderField::BaseUrl),
                            &dispatch,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(180.0))
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme::text_secondary())
                                        .child("Default model (legacy fallback / Test chat)"),
                                )
                                .child(
                                    div()
                                        .id("provider-field-model")
                                        .h(px(30.0))
                                        .px(px(9.0))
                                        .rounded(px(6.0))
                                        .bg(theme::bg_base())
                                        .border_1()
                                        .border_color(theme::border_strong())
                                        .hover(|s| s.border_color(theme::accent()))
                                        .flex()
                                        .items_center()
                                        .overflow_hidden()
                                        .text_size(px(12.0))
                                        .text_color(if form.model.is_empty() {
                                            theme::text_muted()
                                        } else {
                                            theme::text_primary()
                                        })
                                        .cursor_pointer()
                                        .on_click(dispatch.on_click(AppAction::OpenProviderModelSearch))
                                        .child(if form.model.is_empty() {
                                            "Choose model…".to_owned()
                                        } else {
                                            form.model.clone()
                                        }),
                                ),
                        ),
                )
                .child(search_el)
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.0))
                        .child(key_field)
                        .child(text_field(
                            "provider-field-env",
                            "API key env var",
                            &form.api_key_env,
                            "OPENROUTER_API_KEY",
                            is_focused(ProviderField::ApiKeyEnv),
                            AppAction::ProviderFormField(ProviderField::ApiKeyEnv),
                            &dispatch,
                        ))
                        .child(text_field(
                            "provider-field-context",
                            "Context",
                            &form.context,
                            "131072",
                            is_focused(ProviderField::Context),
                            AppAction::ProviderFormField(ProviderField::Context),
                            &dispatch,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child({
                            let mut left = div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(button(
                                    "provider-toggle-enabled".to_owned(),
                                    if form.enabled { "Enabled" } else { "Disabled" },
                                    AppAction::ProviderToggleEnabled,
                                    &dispatch,
                                ));
                            if form.editing.is_some() {
                                left = left.child(button(
                                    "provider-clear-key-toggle".to_owned(),
                                    if form.clear_key { "Will clear key" } else { "Clear key" },
                                    AppAction::ProviderClearKeyToggle,
                                    &dispatch,
                                ));
                            }
                            left
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(button(
                                    "provider-form-cancel".to_owned(),
                                    "Cancel",
                                    AppAction::CancelProviderForm,
                                    &dispatch,
                                ))
                                .child(button(
                                    "provider-form-save".to_owned(),
                                    "Save provider",
                                    AppAction::SaveProviderForm,
                                    &dispatch,
                                )),
                        ),
                ),
        );
    }

    if let Some((id, result)) = props.provider_test {
        root = root.child(test_result_panel(id, result));
    }

    if let Some(panel) = props.provider_models {
        let query_focused =
            props.settings_input == Some(SettingsInput::ProviderModelsQuery);
        let query_display = if panel.query.is_empty() {
            if query_focused {
                "|".to_owned()
            } else {
                "Filter models…".to_owned()
            }
        } else if query_focused {
            format!("{}|", panel.query)
        } else {
            panel.query.clone()
        };
        let mut panel_ui = panel_card()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme::text_primary())
                            .child(format!("Models · {}", panel.provider_id)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(button(
                                "provider-models-refresh".to_owned(),
                                if panel.loading { "Loading…" } else { "Search / Refresh" },
                                AppAction::RefreshProviderModels,
                                &dispatch,
                            ))
                            .child(button(
                                "provider-models-close".to_owned(),
                                "Close",
                                AppAction::CloseProviderModels,
                                &dispatch,
                            )),
                    ),
            )
            .child(
                div()
                    .id("provider-models-query")
                    .h(px(30.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(if query_focused {
                        theme::accent()
                    } else {
                        theme::border_strong()
                    })
                    .flex()
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(if panel.query.is_empty() && !query_focused {
                        theme::text_muted()
                    } else {
                        theme::text_primary()
                    })
                    .cursor_text()
                    .on_click(dispatch.on_click(AppAction::ProviderModelsQueryField))
                    .child(query_display),
            );
        if let Some(response) = &panel.response {
            if let Some(warning) = &response.warning {
                panel_ui = panel_ui.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::status_warn())
                        .child(warning.clone()),
                );
            }
            let mut list = div().flex().flex_col().gap(px(4.0));
            for model in response.models.iter().take(120) {
                let meta = model
                    .context_length
                    .map(|ctx| format!(" · {} ctx", ctx))
                    .unwrap_or_default();
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(6.0))
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_base())
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_primary())
                                .child(format!("{}{}", model.id, meta)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(button(
                                    format!("provider-model-test-{}", model.id),
                                    "Test",
                                    AppAction::TestProvider {
                                        id: panel.provider_id.clone(),
                                        mode: "chat".to_owned(),
                                        model: Some(model.id.clone()),
                                    },
                                    &dispatch,
                                ))
                                .child(button(
                                    format!("provider-model-add-{}", model.id),
                                    "+ Shortlist",
                                    AppAction::AddModelToShortlist(model.id.clone()),
                                    &dispatch,
                                )),
                        ),
                );
            }
            if response.models.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child("No models matched."),
                );
            }
            panel_ui = panel_ui.child(
                div()
                    .id("provider-models-results-scroll")
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(list),
            );
        } else if panel.loading {
            panel_ui = panel_ui.child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child("Loading models…"),
            );
        }
        if let Some(error) = &panel.error {
            panel_ui = panel_ui.child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::status_err())
                    .child(error.clone()),
            );
        }
        root = root.child(panel_ui);
    }

    for provider in props.providers {
        root = root.child(provider_card(provider, props));
    }
    if props.providers.is_empty() {
        root = root.child(
            panel_card().p(px(12.0)).child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child(if props.providers_loaded {
                        "No providers configured. Add one to select models."
                    } else {
                        "Loading providers…"
                    }),
            ),
        );
    }
    root.into_any_element()
}

