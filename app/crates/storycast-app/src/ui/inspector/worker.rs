//! Worker inspector detail pane: live active tasks, recent activity, lifecycle actions, chain, tuning.

use super::ChainAction;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, Tone};
use crate::state::{TaskStage, WorkerVisualState, WorkspaceSnapshot};
use crate::theme;
use crate::ui::modal::ConfirmModalSpec;
use crate::ui::widgets::{action_btn, badge, chip, icon_btn, panel_card, section_title, status_dot};
use bm_protocol::{AutoOffMode, AutoOffPolicy, ConfiguredWorker, LogLevel, TaskState, WorkerKind, WorkerSummary};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_saved(
    saved: Option<&ConfiguredWorker>,
    visual: Option<WorkerVisualState>,
    dispatch: &Dispatch,
) -> AnyElement {
    let Some(cw) = saved else {
        return div()
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child("Select a musician in Orchestra.")
            .into_any_element();
    };
    let (status_label, status_col) = match visual {
        Some(WorkerVisualState::Provisioning) => ("Provisioning…", theme::status_warn()),
        Some(WorkerVisualState::Failed) => ("Failed", theme::status_err()),
        None => ("Offline", theme::status_idle()),
    };
    let (kind_label, detail) = match &cw.kind {
        WorkerKind::Local => ("Local worker".to_owned(), "Runs on this device".to_owned()),
        WorkerKind::Ssh { host, dir, .. } => (
            format!("SSH · {host}"),
            dir.clone().unwrap_or_else(|| "Default remote dir".to_owned()),
        ),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(format!("@{}", cw.alias)),
                )
                .child(badge(status_label, status_col)),
        )
        .child(
            panel_card()
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(section_title("CONFIGURATION"))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_primary())
                        .child(kind_label),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(detail),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(action_btn(
                    "saved-worker-wake",
                    "play",
                    "Wake / Connect",
                    Tone::Ok,
                    dispatch,
                    AppAction::WakeSavedWorker(cw.alias.clone()),
                ))
                .child(action_btn(
                    "saved-worker-remove",
                    "trash",
                    "Remove",
                    Tone::Err,
                    dispatch,
                    AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: format!("Remove saved worker @{}?", cw.alias),
                        message: "This removes the saved worker configuration from workspace settings.".to_owned(),
                        detail: None,
                        confirm_label: "Remove".to_owned(),
                        tone: Tone::Err,
                        action: Box::new(AppAction::RemoveSavedWorker(cw.alias.clone())),
                    })),
                )),
        )
        .into_any_element()
}

pub fn render(
    worker: Option<&WorkerSummary>,
    snap: &WorkspaceSnapshot,
    engine: Option<&str>,
    dispatch: &Dispatch,
) -> AnyElement {
    let Some(w) = worker else {
        return div()
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child("Select a musician in Orchestra.")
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
        let label = match w.active_step.as_deref().and_then(TaskStage::from_step) {
            Some(st) => st.active_label().to_owned(),
            None => format!("Working ({})", w.active_jobs),
        };
        (label, theme::status_ok())
    } else {
        ("Waiting".to_owned(), theme::accent())
    };

    let mut actions = div().flex().items_center().flex_wrap().gap(px(6.0));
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
                AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                    title: format!("Disconnect @{}?", w.alias),
                    message: "Disconnect this worker from the conductor (it will stay on standby)."
                        .to_owned(),
                    detail: None,
                    confirm_label: "Disconnect".to_owned(),
                    tone: Tone::Warn,
                    action: Box::new(AppAction::DisconnectWorker {
                        worker_id: w.worker_id.clone(),
                        shutdown: false,
                    }),
                })),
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
            AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                title: format!("Shutdown @{}?", w.alias),
                message: "Terminate the worker process on its host.".to_owned(),
                detail: None,
                confirm_label: "Shutdown".to_owned(),
                tone: Tone::Err,
                action: Box::new(AppAction::DisconnectWorker {
                    worker_id: w.worker_id.clone(),
                    shutdown: true,
                }),
            })),
        ))
        .child(icon_btn(
            "worker-remove",
            "trash",
            28.0,
            Tone::Muted,
            dispatch,
            AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                title: format!("Remove saved worker @{}?", w.alias),
                message: "Remove this worker from the workspace's saved workers list.".to_owned(),
                detail: None,
                confirm_label: "Remove".to_owned(),
                tone: Tone::Err,
                action: Box::new(AppAction::RemoveSavedWorker(w.alias.clone())),
            })),
        ));

    // Active tasks section (all live job details moved from Fleet cards into the Inspector).
    let mut tasks_section = div().flex().flex_col().gap(px(5.0));
    if !w.active_tasks.is_empty() {
        for (i, task) in w.active_tasks.iter().enumerate() {
            let stage_col = TaskStage::from_step(&task.step)
                .map(TaskStage::color)
                .unwrap_or_else(theme::accent);
            let mut row = div()
                .id(gpui::SharedString::from(format!("worker-task-{i}")))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(stage_col)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_dot(stage_col))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.0))
                                .text_color(theme::text_primary())
                                .child(task.step.clone()),
                        ),
                )
                .child(chip(task.label.clone()));
            if let Some(ord) = task.chapter_ordinal {
                row = row
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::bg_hover()))
                    .on_click(dispatch.on_click(AppAction::Inspect(EntityRef::Chapter(ord))));
            }
            tasks_section = tasks_section.child(row);
        }
    } else if w.active_jobs > 0 {
        let step_text = w
            .active_step
            .clone()
            .unwrap_or_else(|| "Working".to_owned());
        tasks_section = tasks_section.child(
            panel_card()
                .px(px(8.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(step_text),
                )
                .child(chip(format!("{} job(s)", w.active_jobs))),
        );
    } else {
        tasks_section = tasks_section.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("Idle — no active tasks."),
        );
    }

    // Recent worker-filtered logs (up to 5).
    let worker_logs: Vec<_> = snap
        .logs
        .iter()
        .rev()
        .filter(|l| l.worker_alias.as_deref() == Some(w.alias.as_str()) && !l.message.is_empty())
        .take(5)
        .collect();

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

    let mut root = div()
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
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text_primary())
                                .child(format!("@{}", w.alias)),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(format!("v{}", w.version)),
                        ),
                )
                .child(badge(status_label, status_color)),
        )
        .child(actions)
        .child(section_title("ACTIVE TASKS"))
        .child(tasks_section)
        .child(section_title("PRIORITY CHAIN"))
        .child(chain_col)
        .child(section_title("CAPABILITIES"))
        .child({
            let mut caps = div().flex().flex_wrap().gap(px(4.0));
            if w.capabilities.is_empty() {
                caps = caps.child(chip("none"));
            } else {
                for cap in &w.capabilities {
                    let label = if let Some(engine) = cap.strip_prefix("tts:") {
                        match w.backends.get(engine) {
                            Some(backend) => format!("{engine} · {backend}"),
                            None => cap.clone(),
                        }
                    } else {
                        cap.clone()
                    };
                    caps = caps.child(chip(label));
                }
            }
            caps
        })
        .child(section_title("LOCAL BACKEND"))
        .child({
            let ws_prec = snap
                .settings
                .get("speak")
                .and_then(|v| v.get("precision"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "default")
                .unwrap_or("q4");
            let active_running = w
                .backends
                .get("chatterbox")
                .map(String::as_str)
                .unwrap_or("none");
            let active_pref = snap.device_chatterbox_backend.as_deref();
            let choices: [(&str, Option<&str>, Option<&str>); 4] = [
                ("Auto", None, None),
                ("MLX", Some("mlx"), Some("fp16")),
                ("ONNX fp16", Some("onnx-fp16"), Some("fp16")),
                ("ONNX q4", Some("onnx"), Some("q4")),
            ];
            let mut row = div().flex().flex_wrap().gap(px(4.0));
            for (idx, (label, val, req_prec)) in choices.into_iter().enumerate() {
                let compatible = req_prec.is_none_or(|p| p.eq_ignore_ascii_case(ws_prec));
                let is_on = active_pref == val && compatible;
                let mut pill = div()
                    .id(gpui::SharedString::from(format!("worker-backend-{idx}")))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .border_1()
                    .text_size(px(10.0))
                    .child(label);
                if !compatible {
                    pill = pill
                        .bg(theme::bg_surface())
                        .border_color(theme::border())
                        .text_color(theme::text_muted())
                        .opacity(0.45);
                } else {
                    pill = pill
                        .bg(if is_on {
                            theme::accent()
                        } else {
                            theme::bg_elevated()
                        })
                        .border_color(if is_on {
                            theme::accent()
                        } else {
                            theme::border()
                        })
                        .text_color(if is_on {
                            theme::bg_base()
                        } else {
                            theme::text_secondary()
                        })
                        .hover(|s| {
                            if is_on {
                                s.opacity(0.9)
                            } else {
                                s.bg(theme::bg_hover())
                            }
                        })
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::SetDeviceChatterboxBackend(
                            val.map(str::to_owned),
                        )));
                }
                row = row.child(pill);
            }
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(format!(
                            "Workspace: {ws_prec} · Running: {active_running}"
                        )),
                )
                .child(row)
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
        );

    if !worker_logs.is_empty() {
        let mut logs_col = div().flex().flex_col().gap(px(3.0));
        for rec in worker_logs {
            let dot = match rec.level {
                LogLevel::Error => theme::status_err(),
                LogLevel::Warn => theme::status_warn(),
                _ => theme::status_ok(),
            };
            logs_col = logs_col.child(
                div()
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(theme::bg_elevated())
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(status_dot(dot))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.0))
                            .text_color(theme::text_secondary())
                            .child(rec.message.clone()),
                    ),
            );
        }
        root = root.child(section_title("RECENT ACTIVITY")).child(logs_col);
    }

    root.into_any_element()
}
