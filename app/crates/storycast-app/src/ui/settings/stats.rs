//! LLM stats tab: calls, successes/retries, route errors, tokens/cost/latency, gate failures.

use super::*;
use crate::dispatch::AppAction;
use crate::theme;
use crate::ui::widgets::{badge, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};
use serde_json::Value;

fn num(value: &Value, pointer: &str) -> f64 {
    value.pointer(pointer).and_then(Value::as_f64).unwrap_or(0.0)
}

fn filter_field(
    props: &SettingsProps<'_>,
    id: &'static str,
    label: &'static str,
    field: StatsFilterField,
    placeholder: &'static str,
) -> impl IntoElement {
    let focused = props.settings_input == Some(SettingsInput::Stats(field));
    let value = props.stats_filters.active(field);
    let display = if value.is_empty() {
        if focused { "|".to_owned() } else { placeholder.to_owned() }
    } else if focused {
        format!("{value}|")
    } else {
        value.to_owned()
    };
    div()
        .flex_1()
        .min_w(px(120.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(
            div()
                .id(id)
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
                .text_color(if value.is_empty() && !focused {
                    theme::text_muted()
                } else {
                    theme::text_primary()
                })
                .cursor_text()
                .on_click(props.dispatch.on_click(AppAction::StatsFilterField(field)))
                .child(display),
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
                        .child(section_title("LLM STATS"))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_muted())
                                .child("Aggregated from workspace ledger calls, route attempts, and gate verdicts."),
                        ),
                )
                .child(
                    div()
                        .id("stats-refresh")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::RefreshStats))
                        .child(if props.stats_loading { "Loading…" } else { "Refresh" }),
                ),
        )
        .child(
            panel_card()
                .p(px(10.0))
                .flex()
                .items_end()
                .gap(px(8.0))
                .child(filter_field(
                    props,
                    "stats-filter-step",
                    "Step",
                    StatsFilterField::Step,
                    "digest.repair",
                ))
                .child(filter_field(
                    props,
                    "stats-filter-provider",
                    "Provider",
                    StatsFilterField::Provider,
                    "openrouter",
                ))
                .child(filter_field(
                    props,
                    "stats-filter-model",
                    "Model",
                    StatsFilterField::Model,
                    "z-ai/glm-5.3:free",
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .id("stats-apply-filters")
                                .px(px(9.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .bg(theme::accent())
                                .text_size(px(11.0))
                                .text_color(theme::bg_base())
                                .cursor_pointer()
                                .on_click(dispatch.on_click(AppAction::RefreshStats))
                                .child("Apply"),
                        )
                        .child(
                            div()
                                .id("stats-clear-filters")
                                .px(px(9.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(theme::border_strong())
                                .text_size(px(11.0))
                                .text_color(theme::text_primary())
                                .cursor_pointer()
                                .on_click(dispatch.on_click(AppAction::ClearStatsFilters))
                                .child("Clear"),
                        ),
                ),
        );
    let Some(stats) = props.stats else {
        root = root.child(
            panel_card().p(px(12.0)).child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child("No stats loaded yet. Click Refresh."),
            ),
        );
        return root.into_any_element();
    };
    let totals = stats.get("totals").unwrap_or(&Value::Null);
    let cards = [
        ("Calls", format!("{:.0}", num(totals, "/calls"))),
        ("Successes", format!("{:.0}", num(totals, "/successes"))),
        ("Retries", format!("{:.0}", num(totals, "/retries"))),
        (
            "Fallback",
            format!(
                "{:.0} / {:.0}",
                num(totals, "/fallback_successes"),
                num(totals, "/fallback_attempts")
            ),
        ),
        ("Route errors", format!("{:.0}", num(totals, "/route_errors"))),
        (
            "Tokens",
            format!(
                "{:.0} in / {:.0} out",
                num(totals, "/tokens_in"),
                num(totals, "/tokens_out")
            ),
        ),
        ("Cost", format!("${:.4}", num(totals, "/cost"))),
    ];
    let mut cards_row = div().flex().items_center().gap(px(8.0)).flex_wrap();
    for (label, value) in cards {
        cards_row = cards_row.child(
            panel_card()
                .p(px(10.0))
                .min_w(px(120.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .text_color(theme::text_primary())
                        .child(value),
                ),
        );
    }
    root = root.child(cards_row);

    let groups = stats
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut group_card = panel_card().p(px(12.0)).flex().flex_col().gap(px(6.0)).child(
        div()
            .text_size(px(12.0))
            .text_color(theme::text_primary())
            .child(format!("By step × provider × model ({})", groups.len())),
    );
    if groups.is_empty() {
        group_card = group_card.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No LLM calls recorded yet."),
        );
    }
    for group in groups.iter().take(200) {
        let step = group.get("step").and_then(Value::as_str).unwrap_or("?");
        let provider = group.get("provider").and_then(Value::as_str).unwrap_or("");
        let model = group.get("model").and_then(Value::as_str).unwrap_or("");
        let tier = group.get("tier").and_then(Value::as_str).unwrap_or("");
        let calls = group.get("calls").and_then(Value::as_u64).unwrap_or(0);
        let successes = group.get("successes").and_then(Value::as_u64).unwrap_or(0);
        let retries = group.get("retries").and_then(Value::as_u64).unwrap_or(0);
        let fb = group.get("fallback_successes").and_then(Value::as_u64).unwrap_or(0);
        let fb_attempts = group.get("fallback_attempts").and_then(Value::as_u64).unwrap_or(0);
        let tokens_in = group.get("tokens_in").and_then(Value::as_u64).unwrap_or(0);
        let tokens_out = group.get("tokens_out").and_then(Value::as_u64).unwrap_or(0);
        let cost = group.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
        let avg = group
            .get("avg_latency_ms")
            .and_then(Value::as_f64)
            .map(|v| format!("{v:.0} ms"))
            .unwrap_or_else(|| "-".to_owned());
        let max = group
            .get("max_latency_ms")
            .and_then(Value::as_u64)
            .map(|v| format!("{v} ms"))
            .unwrap_or_else(|| "-".to_owned());
        let mut errors = Vec::new();
        if let Some(map) = group.get("route_errors").and_then(Value::as_object) {
            for (code, count) in map {
                errors.push(format!("{code}×{}", count.as_u64().unwrap_or(0)));
            }
        }
        let error_text = if errors.is_empty() {
            String::new()
        } else {
            format!(" · errors: {}", errors.join(", "))
        };
        group_card = group_card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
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
                                .child(format!("{step} · {provider} / {model}")),
                        )
                        .child(badge(
                            if tier.is_empty() {
                                "legacy".to_owned()
                            } else {
                                tier.to_owned()
                            },
                            if tier == "fallback" {
                                theme::status_warn()
                            } else {
                                theme::status_idle()
                            },
                        )),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_secondary())
                        .child(format!(
                            "calls {calls} · ok {successes} · retries {retries} · fallback ok/attempts {fb}/{fb_attempts} · tokens {tokens_in}/{tokens_out} · ${cost:.4} · latency avg {avg} max {max}{error_text}"
                        )),
                ),
        );
    }
    root = root.child(group_card);

    for (key, title) in [
        ("script_errors", "Gate/script failures"),
        ("kernel_refusals", "Kernel refusals"),
        ("tts_failures", "Render/TTS failures"),
    ] {
        let list = stats
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if list.is_empty() {
            continue;
        }
        let mut card = panel_card().p(px(12.0)).flex().flex_col().gap(px(5.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_primary())
                .child(format!("{title} ({})", list.len())),
        );
        for item in list.iter().take(200) {
            let step = item.get("step").and_then(Value::as_str).unwrap_or("?");
            let code = item.get("code").and_then(Value::as_str).unwrap_or("?");
            let by = item.get("by").and_then(Value::as_str).unwrap_or("kernel");
            let count = item.get("count").and_then(Value::as_u64).unwrap_or(0);
            card = card.child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_secondary())
                    .child(format!("{step} · {by} · {code} ×{count}")),
            );
        }
        root = root.child(card);
    }
    root.into_any_element()
}
