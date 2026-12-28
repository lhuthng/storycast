//! Workspace Models tab: default, shortlist, per-step designated/fallback, picker.

use super::*;
use crate::client::{ModelRef, ProviderInfo};
use crate::dispatch::AppAction;
use crate::theme;
use crate::ui::widgets::{badge, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};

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

fn ref_warning(providers: &[ProviderInfo], model: &ModelRef) -> Option<String> {
    let Some(provider) = providers.iter().find(|p| p.id == model.provider) else {
        return Some(format!("provider {} missing", model.provider));
    };
    let (label, _) = super::providers::health_state(provider);
    if label != "Active" {
        return Some(format!("{label} ({})", provider.id));
    }
    if let Some(health) = provider.health.models.get(&model.model) {
        if health.state == "unavailable" {
            return Some(format!("model unavailable ({})", model.model));
        }
    }
    None
}

fn ref_button(
    id: String,
    label: String,
    target: ModelPickerTarget,
    dispatch: &crate::dispatch::Dispatch,
) -> impl IntoElement {
    div()
        .id(gpui::SharedString::from(id))
        .flex_1()
        .min_w_0()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(theme::bg_base())
        .border_1()
        .border_color(theme::border_strong())
        .hover(|s| s.border_color(theme::accent()))
        .text_size(px(11.0))
        .text_color(theme::text_primary())
        .cursor_pointer()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .on_click(dispatch.on_click(AppAction::OpenModelPicker(target)))
        .child(label)
}

fn picker_panel(props: &SettingsProps<'_>, picker: &ModelPickerState) -> AnyElement {
    let dispatch = props.dispatch.clone();
    let query_focused = props.settings_input == Some(SettingsInput::PickerQuery);
    let manual_focused = props.settings_input == Some(SettingsInput::PickerManual);
    let target_label = match &picker.target {
        ModelPickerTarget::Default => "default model".to_owned(),
        ModelPickerTarget::StepModel(step) => format!("{step} designated model"),
        ModelPickerTarget::StepFallback(step) => format!("{step} fallback model"),
        ModelPickerTarget::Shortlist => "shortlist".to_owned(),
    };
    let mut providers_row = div().flex().items_center().gap(px(5.0)).flex_wrap();
    for provider in props.providers {
        let active = picker.provider.as_deref() == Some(provider.id.as_str());
        providers_row = providers_row.child(
            div()
                .id(gpui::SharedString::from(format!("picker-provider-{}", provider.id)))
                .px(px(8.0))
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
                .on_click(dispatch.on_click(AppAction::ModelPickerProvider(provider.id.clone())))
                .child(provider.id.clone()),
        );
    }
    if props.providers.is_empty() {
        providers_row = providers_row.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No providers loaded; open Providers to configure one."),
        );
    }
    let query_display = if picker.query.is_empty() {
        if query_focused { "|".to_owned() } else { "Search models…".to_owned() }
    } else if query_focused {
        format!("{}|", picker.query)
    } else {
        picker.query.clone()
    };
    let manual_display = if picker.manual.is_empty() {
        if manual_focused { "|".to_owned() } else { "Or enter a model ID manually".to_owned() }
    } else if manual_focused {
        format!("{}|", picker.manual)
    } else {
        picker.manual.clone()
    };
    let mut panel = panel_card()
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
                        .child(format!("Pick {}", target_label)),
                )
                .child(button(
                    "model-picker-close".to_owned(),
                    "Close",
                    AppAction::CloseModelPicker,
                    &dispatch,
                )),
        )
        .child(providers_row)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id("model-picker-query")
                        .flex_1()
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
                        .text_color(if picker.query.is_empty() && !query_focused {
                            theme::text_muted()
                        } else {
                            theme::text_primary()
                        })
                        .cursor_text()
                        .on_click(dispatch.on_click(AppAction::ModelPickerQueryField))
                        .child(query_display),
                )
                .child(button(
                    "model-picker-search".to_owned(),
                    if picker.loading { "Searching…" } else { "Search" },
                    AppAction::SearchModelPicker { refresh: false },
                    &dispatch,
                ))
                .child(button(
                    "model-picker-refresh".to_owned(),
                    "Refresh",
                    AppAction::SearchModelPicker { refresh: true },
                    &dispatch,
                )),
        );
    if let Some(warning) = &picker.warning {
        panel = panel.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::status_warn())
                .child(warning.clone()),
        );
    }
    if let Some(error) = &picker.error {
        panel = panel.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::status_err())
                .child(error.clone()),
        );
    }
    let mut results = div().flex().flex_col().gap(px(3.0));
    for model in picker.models.iter().take(120) {
        let meta = model
            .context_length
            .map(|ctx| format!(" · {} ctx", ctx))
            .unwrap_or_default();
        results = results.child(
            div()
                .id(gpui::SharedString::from(format!("model-pick-{}", model.id)))
                .flex()
                .items_center()
                .justify_between()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(theme::bg_base())
                .hover(|s| s.bg(theme::bg_hover()))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::PickModel(model.id.clone())))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(format!("{}{}", model.id, meta)),
                ),
        );
    }
    if picker.models.is_empty() && !picker.loading {
        results = results.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No results yet. Search or enter a model ID below."),
        );
    }
    panel = panel.child(
        div()
            .id("model-picker-results-scroll")
            .max_h(px(240.0))
            .overflow_y_scroll()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(results),
    );
    panel = panel.child(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .id("model-picker-manual")
                    .flex_1()
                    .h(px(30.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(if manual_focused {
                        theme::accent()
                    } else {
                        theme::border_strong()
                    })
                    .flex()
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(if picker.manual.is_empty() && !manual_focused {
                        theme::text_muted()
                    } else {
                        theme::text_primary()
                    })
                    .cursor_text()
                    .on_click(dispatch.on_click(AppAction::PickerManualField))
                    .child(manual_display),
            )
            .child(button(
                "model-picker-use-manual".to_owned(),
                "Use model ID",
                AppAction::PickManualModel,
                &dispatch,
            )),
    );
    panel.into_any_element()
}

pub(super) fn render(props: &SettingsProps<'_>) -> AnyElement {
    let dispatch = props.dispatch.clone();
    let form = props.models_form;
    let mut root = div().flex().flex_col().gap(px(12.0));

    root = root.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(section_title("WORKSPACE MODELS"))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_muted())
                            .child("Required default model; each step may set a designated model and optional fallback (null falls back to default). Failover only on availability errors and does not spend asks."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(button(
                        "models-reload".to_owned(),
                        if form.dirty { "Save models" } else { "Reload" },
                        if form.dirty {
                            AppAction::SaveModelsSettings
                        } else {
                            AppAction::SetSettingsTab(SettingsTab::Models)
                        },
                        &dispatch,
                    )),
            ),
    );
    if let Some(error) = &form.error {
        root = root.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .p(px(9.0))
                .rounded(px(6.0))
                .bg(gpui::rgb(0x241416))
                .border_1()
                .border_color(gpui::rgb(0x5c262a))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::status_err())
                        .child(error.clone()),
                )
                .child(button(
                    "models-dismiss-error".to_owned(),
                    "Dismiss",
                    AppAction::DismissModelsError,
                    &dispatch,
                )),
        );
    }

    let default_label = form
        .default
        .as_ref()
        .map(ModelRef::label)
        .unwrap_or_else(|| "Select default model…".to_owned());
    let mut default_card = panel_card()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_primary())
                .child("Default model (required)"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(ref_button(
                    "models-default-picker".to_owned(),
                    default_label,
                    ModelPickerTarget::Default,
                    &dispatch,
                )),
        );
    if let Some(default) = &form.default {
        if let Some(warning) = ref_warning(props.providers, default) {
            default_card = default_card.child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::status_warn())
                    .child(format!("Warning: {warning}")),
            );
        }
    }
    root = root.child(default_card);

    if let Some(picker) = props.model_picker {
        root = root.child(picker_panel(props, picker));
    }

    let mut shortlist = panel_card()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_primary())
                        .child("Model shortlist (preselected candidates)"),
                )
                .child(button(
                    "models-shortlist-add".to_owned(),
                    "Add model…",
                    AppAction::OpenModelPicker(ModelPickerTarget::Shortlist),
                    &dispatch,
                )),
        );
    for (index, model) in form.shortlist.iter().enumerate() {
        let mut uses = Vec::new();
        if form.default.as_ref() == Some(model) {
            uses.push("default".to_owned());
        }
        for (step, _) in MODEL_STEPS {
            if form.step_model(step) == Some(model) {
                uses.push(format!("{step} designated"));
            }
            if form.step_fallback(step) == Some(model) {
                uses.push(format!("{step} fallback"));
            }
        }
        let mut row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(theme::bg_base())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_primary())
                            .child(model.label()),
                    )
                    .child(if uses.is_empty() {
                        div().into_any_element()
                    } else {
                        badge(format!("in use: {}", uses.join(", ")), theme::accent())
                            .into_any_element()
                    }),
            );
        if let Some(warning) = ref_warning(props.providers, model) {
            row = row.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme::status_warn())
                    .child(warning),
            );
        }
        row = row.child(button(
            format!("shortlist-remove-{index}"),
            "Remove",
            AppAction::RemoveShortlist(index),
            &dispatch,
        ));
        shortlist = shortlist.child(row);
    }
    if form.shortlist.is_empty() {
        shortlist = shortlist.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("Shortlist is empty. Pickers can still search providers or enter model IDs."),
        );
    }
    root = root.child(shortlist);

    let mut steps_card = panel_card().p(px(12.0)).flex().flex_col().gap(px(8.0));
    steps_card = steps_card.child(
        div()
            .text_size(px(12.0))
            .text_color(theme::text_primary())
            .child("Per-step models"),
    );
    for (step, label) in MODEL_STEPS {
        let designated = form.step_model(step);
        let fallback = form.step_fallback(step);
        let mut chain = Vec::new();
        if let Some(model) = designated {
            chain.push(model.label());
        }
        if let Some(model) = fallback {
            chain.push(model.label());
        }
        if let Some(default) = &form.default {
            chain.push(default.label());
        }
        let mut deduped = Vec::new();
        for item in chain {
            if !deduped.contains(&item) {
                deduped.push(item);
            }
        }
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .p(px(8.0))
            .rounded(px(7.0))
            .bg(theme::bg_base())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme::text_primary())
                            .child(format!("{} · {}", label, step)),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .child(format!("Effective chain: {}", deduped.join(" → "))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme::text_secondary())
                            .child("Designated"),
                    )
                    .child(ref_button(
                        format!("step-model-{step}"),
                        designated
                            .map(ModelRef::label)
                            .unwrap_or_else(|| "Use default".to_owned()),
                        ModelPickerTarget::StepModel(step.to_owned()),
                        &dispatch,
                    ))
                    .child(if designated.is_some() {
                        button(
                            format!("step-model-clear-{step}"),
                            "Clear",
                            AppAction::ClearStepModel {
                                step: step.to_owned(),
                                fallback: false,
                            },
                            &dispatch,
                        )
                        .into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme::text_secondary())
                            .child("Fallback"),
                    )
                    .child(if designated.is_some() {
                        ref_button(
                            format!("step-fallback-{step}"),
                            fallback
                                .map(ModelRef::label)
                                .unwrap_or_else(|| "Use default".to_owned()),
                            ModelPickerTarget::StepFallback(step.to_owned()),
                            &dispatch,
                        )
                        .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .text_size(px(11.0))
                            .text_color(theme::text_muted())
                            .child("Set a designated model first")
                            .into_any_element()
                    })
                    .child(if fallback.is_some() && designated.is_some() {
                        button(
                            format!("step-fallback-clear-{step}"),
                            "Clear",
                            AppAction::ClearStepModel {
                                step: step.to_owned(),
                                fallback: true,
                            },
                            &dispatch,
                        )
                        .into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            );
        for model in [designated, fallback].into_iter().flatten() {
            if let Some(warning) = ref_warning(props.providers, model) {
                row = row.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::status_warn())
                        .child(format!("Warning for {}: {warning}", model.model)),
                );
            }
        }
        steps_card = steps_card.child(row);
    }
    root = root.child(steps_card);

    if form.dirty {
        root = root.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .child(button(
                    "models-save".to_owned(),
                    "Save model settings",
                    AppAction::SaveModelsSettings,
                    &dispatch,
                )),
        );
    }
    root.into_any_element()
}
