//! Worker inspector detail pane: lifecycle actions, priority chain, capabilities, tuning.

use super::ChainAction;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::theme;
use crate::ui::widgets::{badge, chip, icon_btn, panel_card, section_title};
use bm_protocol::{AutoOffMode, AutoOffPolicy, TaskState, WorkerSummary};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render(
    worker: Option<&WorkerSummary>,
    engine: Option<&str>,
    dispatch: &Dispatch,
) -> AnyElement {
    let Some(w) = worker else {
        return div()
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child("Select a worker in Fleet.")
            .into_any_element();
    };

    let total_entries = w.priority_chain.entries.len();
    let mut chain_col = div().flex().flex_col().gap(px(5.0));
    for (idx, entry) in w.priority_chain.entries.iter().enumerate() {
        let (state_label, state_color, is_unavailable) = match &entry.state {
            TaskState::Active => ("Active", theme::status_ok(), false),
            TaskState::Disabled => ("Off", theme::status_idle(), false),
            TaskState::Unavailable { reason } => (reason.as_str(), theme::status_warn(), true),
        };
        let mut controls = div().flex().items_center().gap(px(4.0));
        if idx > 0 {
            controls = controls.child(
                div()
                    .id(gpui::SharedString::from(format!("pc-up-{}", entry.step)))
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(3.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::border())
                    .text_size(px(10.0))
                    .text_color(theme::text_secondary())
                    .cursor_pointer()
                    .on_click(dispatch.on_click(AppAction::Chain(ChainAction::MoveUp {
                        worker_id: w.worker_id.clone(),
                        step: entry.step.clone(),
                    })))
                    .child("↑"),
            );
        }
        if idx + 1 < total_entries {
            controls = controls.child(
                div()
                    .id(gpui::SharedString::from(format!("pc-dn-{}", entry.step)))
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(3.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::border())
                    .text_size(px(10.0))
                    .text_color(theme::text_secondary())
                    .cursor_pointer()
                    .on_click(dispatch.on_click(AppAction::Chain(ChainAction::MoveDown {
                        worker_id: w.worker_id.clone(),
                        step: entry.step.clone(),
                    })))
                    .child("↓"),
            );
        }
        let state_badge = if is_unavailable {
            badge(state_label.to_owned(), state_color).into_any_element()
        } else {
            div()
                .id(gpui::SharedString::from(format!("pc-tg-{}", entry.step)))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::Chain(ChainAction::Toggle {
                    worker_id: w.worker_id.clone(),
                    step: entry.step.clone(),
                })))
                .child(badge(state_label.to_owned(), state_color))
                .into_any_element()
        };
        chain_col = chain_col.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(format!("{}. {}", idx + 1, entry.step)),
                )
                .child(controls.child(state_badge)),
        );
    }

    let (status_label, status_color) = if !w.online {
        ("Standby".to_owned(), gpui::rgb(0x60a5fa))
    } else if w.draining {
        ("Draining".to_owned(), theme::status_warn())
    } else if w.active_jobs > 0 {
        let label = match w
            .active_step
            .as_deref()
            .and_then(crate::state::TaskStage::from_step)
        {
            Some(st) => st.active_label().to_owned(),
            None => format!("Working ({})", w.active_jobs),
        };
        (label, theme::status_ok())
    } else {
        ("Waiting".to_owned(), theme::accent())
    };

    let mut actions = div().flex().items_center().gap(px(6.0));
    if w.online {
        let missing_engine: Option<Option<String>> = match engine {
            Some(e) if !w.capabilities.iter().any(|c| c == &format!("tts:{e}")) => {
                Some(Some(e.to_owned()))
            }
            None if !w.capabilities.iter().any(|c| c.starts_with("tts:")) => Some(None),
            _ => None,
        };
        if let Some(engine) = missing_engine {
            let label = engine
                .as_deref()
                .map(|e| format!("Install {e}"))
                .unwrap_or_else(|| "Install engine".to_owned());
            actions = actions.child(
                div()
                    .id("worker-install-engine")
                    .px(px(8.0))
                    .h(px(28.0))
                    .rounded(px(5.0))
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::border())
                    .hover(|s| s.bg(theme::bg_hover()))
                    .flex()
                    .items_center()
                    .text_size(px(11.0))
                    .text_color(theme::text_secondary())
                    .cursor_pointer()
                    .on_click(dispatch.on_click(AppAction::InstallWorkerEngine {
                        worker_id: w.worker_id.clone(),
                        engine,
                    }))
                    .child(label),
            );
        }
        actions = actions
            .child(icon_btn(
                "worker-recheck",
                "refresh",
                28.0,
                Tone::Neutral,
                dispatch,
                AppAction::RecheckWorker(w.worker_id.clone()),
            ))
            .child(
                div()
                    .id("worker-drain")
                    .px(px(8.0))
                    .h(px(28.0))
                    .rounded(px(5.0))
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(if w.draining {
                        theme::status_warn()
                    } else {
                        theme::border()
                    })
                    .hover(|s| s.bg(theme::bg_hover()))
                    .flex()
                    .items_center()
                    .text_size(px(11.0))
                    .text_color(if w.draining {
                        theme::status_warn()
                    } else {
                        theme::text_secondary()
                    })
                    .cursor_pointer()
                    .on_click(dispatch.on_click(AppAction::ToggleDrainWorker(w.worker_id.clone())))
                    .child(if w.draining { "Resume" } else { "Drain" }),
            )
            .child(icon_btn(
                "worker-disconnect",
                "unplug",
                28.0,
                Tone::Warn,
                dispatch,
                AppAction::DisconnectWorker {
                    worker_id: w.worker_id.clone(),
                    shutdown: false,
                },
            ));
    } else {
        actions = actions.child(icon_btn(
            "worker-connect",
            "play",
            28.0,
            Tone::Ok,
            dispatch,
            AppAction::ConnectWorker(w.worker_id.clone()),
        ));
    }
    actions = actions
        .child(icon_btn(
            "worker-shutdown",
            "power",
            28.0,
            Tone::Err,
            dispatch,
            AppAction::DisconnectWorker {
                worker_id: w.worker_id.clone(),
                shutdown: true,
            },
        ))
        .child(icon_btn(
            "worker-remove",
            "trash",
            28.0,
            Tone::Muted,
            dispatch,
            AppAction::RemoveSavedWorker(w.alias.clone()),
        ));

    let cur_jobs = w.max_jobs.unwrap_or(2);
    let next_mode = match w.auto_off.mode {
        AutoOffMode::Never => AutoOffMode::Standby,
        AutoOffMode::Standby => AutoOffMode::Exit,
        AutoOffMode::Exit => AutoOffMode::Never,
    };
    let next_grace = match w.auto_off.grace_secs {
        0..=300 => 600,
        301..=600 => 1200,
        _ => 300,
    };

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.0))
                        .text_color(theme::text_primary())
                        .child(format!("@{}", w.alias)),
                )
                .child(badge(status_label, status_color)),
        )
        .child(actions)
        .child(section_title("PRIORITY CHAIN"))
        .child(chain_col)
        .child(section_title("CAPABILITIES"))
        .child({
            let mut caps = div().flex().flex_wrap().gap(px(4.0));
            if w.capabilities.is_empty() {
                caps = caps.child(chip("none"));
            } else {
                for cap in &w.capabilities {
                    caps = caps.child(chip(cap.clone()));
                }
            }
            caps
        })
        .child(section_title("CONCURRENCY & AUTO-OFF"))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    panel_card()
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .child("Max Jobs"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("worker-jobs-minus")
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(4.0))
                                        .bg(theme::bg_surface())
                                        .border_1()
                                        .border_color(theme::border())
                                        .hover(|s| s.bg(theme::bg_hover()))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.0))
                                        .text_color(theme::text_primary())
                                        .cursor_pointer()
                                        .on_click(dispatch.on_click(AppAction::TuneWorker {
                                            worker_id: w.worker_id.clone(),
                                            max_jobs: Some(cur_jobs.saturating_sub(1).max(1)),
                                            auto_off: None,
                                        }))
                                        .child("−"),
                                )
                                .child(
                                    div()
                                        .w(px(20.0))
                                        .text_center()
                                        .text_size(px(11.0))
                                        .text_color(theme::text_primary())
                                        .child(cur_jobs.to_string()),
                                )
                                .child(
                                    div()
                                        .id("worker-jobs-plus")
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(4.0))
                                        .bg(theme::bg_surface())
                                        .border_1()
                                        .border_color(theme::border())
                                        .hover(|s| s.bg(theme::bg_hover()))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.0))
                                        .text_color(theme::text_primary())
                                        .cursor_pointer()
                                        .on_click(dispatch.on_click(AppAction::TuneWorker {
                                            worker_id: w.worker_id.clone(),
                                            max_jobs: Some((cur_jobs + 1).min(16)),
                                            auto_off: None,
                                        }))
                                        .child("+"),
                                ),
                        ),
                )
                .child(
                    panel_card()
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("worker-auto-off-mode")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(theme::bg_surface())
                                .border_1()
                                .border_color(theme::border_strong())
                                .hover(|s| s.bg(theme::bg_hover()))
                                .text_size(px(10.0))
                                .text_color(theme::text_primary())
                                .cursor_pointer()
                                .on_click(dispatch.on_click(AppAction::TuneWorker {
                                    worker_id: w.worker_id.clone(),
                                    max_jobs: None,
                                    auto_off: Some(AutoOffPolicy {
                                        mode: next_mode,
                                        grace_secs: w.auto_off.grace_secs,
                                    }),
                                }))
                                .child(format!("{:?}", w.auto_off.mode)),
                        )
                        .child(
                            div()
                                .id("worker-auto-off-grace")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(theme::bg_surface())
                                .border_1()
                                .border_color(theme::border())
                                .hover(|s| s.bg(theme::bg_hover()))
                                .text_size(px(10.0))
                                .text_color(theme::text_secondary())
                                .cursor_pointer()
                                .on_click(dispatch.on_click(AppAction::TuneWorker {
                                    worker_id: w.worker_id.clone(),
                                    max_jobs: None,
                                    auto_off: Some(AutoOffPolicy {
                                        mode: w.auto_off.mode,
                                        grace_secs: next_grace,
                                    }),
                                }))
                                .child(format!("grace {}s", w.auto_off.grace_secs)),
                        ),
                ),
        )
        .into_any_element()
}
