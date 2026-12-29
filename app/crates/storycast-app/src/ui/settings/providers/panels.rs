//! Provider summary card, inline model search picker, and test result banner.

use super::*;

pub(super) fn provider_card(
    provider: &ProviderInfo,
    props: &SettingsProps<'_>,
) -> impl IntoElement {
    let dispatch = props.dispatch.clone();
    let (health_label, health_color) = health_state(provider);
    let key_text = if let Some(hint) = &provider.key_hint {
        hint.clone()
    } else if let Some(env) = &provider.api_key_env {
        format!("env: {env} (resolved on executing machine)")
    } else {
        "no key".to_owned()
    };
    let has_key_issue = provider.health.key.state != "ok"
        && !provider.health.key.state.is_empty();
    let model_flags = flagged_models(provider);
    let mut actions = div().flex().items_center().gap(px(5.0)).flex_wrap();
    actions = actions
        .child(button(
            format!("provider-test-models-{}", provider.id),
            "Test models",
            AppAction::TestProvider {
                id: provider.id.clone(),
                mode: "models".to_owned(),
                model: None,
            },
            &dispatch,
        ))
        .child(button(
            format!("provider-test-chat-{}", provider.id),
            "Test chat",
            AppAction::TestProvider {
                id: provider.id.clone(),
                mode: "chat".to_owned(),
                model: (!provider.model.trim().is_empty()).then(|| provider.model.clone()),
            },
            &dispatch,
        ))
        .child(button(
            format!("provider-models-{}", provider.id),
            "Models",
            AppAction::OpenProviderModels(provider.id.clone()),
            &dispatch,
        ))
        .child(button(
            format!("provider-edit-{}", provider.id),
            "Edit",
            AppAction::OpenProviderForm(Some(provider.id.clone())),
            &dispatch,
        ));
    if has_key_issue {
        actions = actions.child(button(
            format!("provider-clear-key-{}", provider.id),
            "Clear flags",
            AppAction::ClearProviderHealth {
                id: provider.id.clone(),
                scope: "key".to_owned(),
                model: None,
            },
            &dispatch,
        ));
    }
    for (model, state) in &model_flags {
        actions = actions.child(button(
            format!("provider-clear-model-{}-{model}", provider.id),
            if state == "unavailable" {
                format!("Clear {model} unavailable")
            } else {
                format!("Clear {model} cooling")
            },
            AppAction::ClearProviderHealth {
                id: provider.id.clone(),
                scope: "model".to_owned(),
                model: Some(model.clone()),
            },
            &dispatch,
        ));
    }
    actions = actions.child(button(
        format!("provider-delete-{}", provider.id),
        "Delete",
        AppAction::RequestConfirm(Box::new(crate::ui::modal::ConfirmModalSpec {
            title: format!("Delete provider {}?", provider.id),
            message: "Deletes this provider entry and its stored API key from the conductor."
                .to_owned(),
            detail: None,
            confirm_label: "Delete".to_owned(),
            tone: crate::entity::Tone::Err,
            action: Box::new(AppAction::DeleteProvider {
                id: provider.id.clone(),
                force: false,
            }),
        })),
        &dispatch,
    ));

    let mut card = panel_card()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme::text_primary())
                                .child(provider.id.clone()),
                        )
                        .child(badge(provider.kind.clone(), theme::status_idle()))
                        .child(badge(health_label, health_color)),
                )
                .child(actions),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(format!(
                    "{} · default model {} · context {}",
                    provider.base_url, provider.model, provider.context
                )),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child(format!("Key: {key_text}")),
        );
    for (model, state) in &model_flags {
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(badge(
                    format!("{model} · {state}"),
                    if state == "unavailable" {
                        theme::status_err()
                    } else {
                        theme::status_warn()
                    },
                )),
        );
    }
    if let Some((error_id, error)) = props.provider_delete_error {
        if error_id == &provider.id {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::status_err())
                            .child(error.clone()),
                    )
                    .child(button(
                        format!("provider-force-delete-{}", provider.id),
                        "Force delete",
                        AppAction::RequestConfirm(Box::new(crate::ui::modal::ConfirmModalSpec {
                            title: format!("Force-delete provider {}?", provider.id),
                            message: "This provider is still referenced by one or more workspaces. Deleting it will break runs until models are reassigned.".to_owned(),
                            detail: Some(error.clone()),
                            confirm_label: "Force Delete".to_owned(),
                            tone: crate::entity::Tone::Err,
                            action: Box::new(AppAction::DeleteProvider {
                                id: provider.id.clone(),
                                force: true,
                            }),
                        })),
                        &dispatch,
                    )),
            );
        }
    }
    card
}


pub(super) fn model_search_ui(
    search: &ProviderModelSearch,
    focused: bool,
    dispatch: &crate::dispatch::Dispatch,
) -> AnyElement {
    let query_display = if search.query.is_empty() {
        if focused { "|".to_owned() } else { "Search models (e.g. :free, flash)…".to_owned() }
    } else if focused {
        format!("{}|", search.query)
    } else {
        search.query.clone()
    };
    let mut panel = div()
        .id("provider-model-search-panel")
        .p(px(8.0))
        .rounded(px(7.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id("provider-model-query")
                        .flex_1()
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
                        .text_size(px(12.0))
                        .text_color(if search.query.is_empty() && !focused {
                            theme::text_muted()
                        } else {
                            theme::text_primary()
                        })
                        .cursor_text()
                        .on_click(dispatch.on_click(AppAction::ProviderModelQueryField))
                        .child(query_display),
                )
                .child(button(
                    "provider-model-search-run".to_owned(),
                    if search.loading { "Searching…" } else { "Search" },
                    AppAction::SearchProviderFormModels,
                    dispatch,
                ))
                .child(button(
                    "provider-model-search-close".to_owned(),
                    "Close",
                    AppAction::OpenProviderModelSearch,
                    dispatch,
                )),
        );
    if let Some(warning) = &search.warning {
        panel = panel.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::status_warn())
                .child(warning.clone()),
        );
    }
    if let Some(error) = &search.error {
        panel = panel.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::status_err())
                .child(error.clone()),
        );
    }
    let mut list = div().flex().flex_col().gap(px(3.0));
    for model in search.models.iter().take(120) {
        let meta = model
            .context_length
            .map(|ctx| format!(" · {} ctx", ctx))
            .unwrap_or_default();
        list = list.child(
            div()
                .id(gpui::SharedString::from(format!("provider-model-option-{}", model.id)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(theme::bg_base())
                .hover(|s| s.bg(theme::bg_hover()))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::ProviderPickModel(model.id.clone())))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(format!("{}{}", model.id, meta)),
                ),
        );
    }
    if search.models.is_empty() && !search.loading {
        list = list.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No models matched. Try another search, or use the typed name below."),
        );
    }
    if search.models.len() > 120 {
        list = list.child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child(format!(
                    "Showing 120 of {} models; refine the search to narrow it.",
                    search.models.len()
                )),
        );
    }
    panel = panel.child(
        div()
            .id("provider-model-search-results")
            .max_h(px(220.0))
            .overflow_y_scroll()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(list),
    );
    let query = search.query.trim().to_owned();
    if !query.is_empty() {
        panel = panel.child(button(
            "provider-model-use-typed".to_owned(),
            format!("Use \"{query}\""),
            AppAction::ProviderPickModel(query),
            dispatch,
        ));
    }
    panel.into_any_element()
}

pub(super) fn test_result_panel(id: &str, result: &ProviderTestResult) -> impl IntoElement {
    let color = if result.ok {
        theme::status_ok()
    } else {
        theme::status_err()
    };
    let detail = if result.ok {
        match result.mode.as_str() {
            "chat" => format!(
                "chat {} OK · {} ms · {} in / {} out",
                result.model.as_deref().unwrap_or("model"),
                result.latency_ms,
                result.tokens_in.unwrap_or(0),
                result.tokens_out.unwrap_or(0)
            ),
            _ => format!(
                "{} models · {} ms",
                result.models_count.unwrap_or(0),
                result.latency_ms
            ),
        }
    } else {
        let model_note = result
            .model
            .as_deref()
            .map(|model| format!("{} · ", model))
            .unwrap_or_default();
        format!(
            "{}{} {}",
            model_note,
            result.error_code.as_deref().unwrap_or("error"),
            result.message.as_deref().unwrap_or("")
        )
    };
    panel_card().p(px(10.0)).flex().flex_col().gap(px(3.0)).child(
        div()
            .text_size(px(12.0))
            .text_color(color)
            .child(format!(
                "Provider {id} test {}: {detail}",
                if result.ok { "passed" } else { "failed" }
            )),
    )
}
