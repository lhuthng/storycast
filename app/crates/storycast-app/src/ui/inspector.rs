//! Right tabbed Inspector drawer: Inductor, Worker (Priority Chain), and Logs.

use crate::icons::icon;
use crate::state::{InspectorTab, LogFilterLevel, WorkspaceSnapshot};
use crate::theme;
use crate::ui::widgets::{badge, chip, panel_card, section_title, status_dot};
use bm_protocol::{LogLevel, TaskState, WorkerSummary};
use gpui::{div, prelude::*, px, AnyElement};

/// Action emitted by the Worker Priority Chain controls.
#[derive(Debug, Clone)]
pub enum ChainAction {
    MoveUp { worker_id: String, step: String },
    MoveDown { worker_id: String, step: String },
    Toggle { worker_id: String, step: String },
}

#[allow(clippy::too_many_arguments)]
pub fn render_inspector(
    active_tab: InspectorTab,
    log_filter: LogFilterLevel,
    snap: &WorkspaceSnapshot,
    selected_worker: Option<&WorkerSummary>,
    on_select_tab: impl Fn(InspectorTab, &mut gpui::App) + 'static,
    on_log_filter: impl Fn(LogFilterLevel, &mut gpui::App) + 'static,
    on_dismiss_stale: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_recheck_worker: impl Fn(String, &mut gpui::App) + 'static,
    on_toggle_drain: impl Fn(String, &mut gpui::App) + 'static,
    on_chain_action: impl Fn(ChainAction, &mut gpui::App) + 'static,
    on_close: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let on_tab = std::rc::Rc::new(on_select_tab);
    let tabs = [InspectorTab::Inductor, InspectorTab::Worker, InspectorTab::Logs];
    let mut tab_bar = div()
        .h(px(38.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between();
    let mut tab_row = div().flex().items_center().gap(px(4.0));
    for tab in tabs {
        let cb = on_tab.clone();
        let active = active_tab == tab;
        tab_row = tab_row.child(
            div()
                .id(gpui::SharedString::from(format!("insp-tab-{}", tab.label())))
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(if active {
                    theme::bg_elevated()
                } else {
                    theme::bg_surface()
                })
                .text_size(px(11.0))
                .text_color(if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                .cursor_pointer()
                .on_click(move |_, _, app| cb(tab, app))
                .child(tab.label()),
        );
    }
    tab_bar = tab_bar.child(tab_row).child(
        div()
            .id("insp-close")
            .w(px(22.0))
            .h(px(22.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme::text_muted())
            .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
            .cursor_pointer()
            .on_click(on_close)
            .child(icon("x", 13.0)),
    );

    let body: AnyElement = match active_tab {
        InspectorTab::Inductor => render_inductor_tab(snap, on_dismiss_stale),
        InspectorTab::Worker => render_worker_tab(
            selected_worker,
            on_recheck_worker,
            on_toggle_drain,
            on_chain_action,
        ),
        InspectorTab::Logs => render_logs_tab(snap, log_filter, on_log_filter),
    };

    div()
        .w(px(336.0))
        .h_full()
        .bg(theme::bg_surface())
        .border_l_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .child(tab_bar)
        .child(div().flex_1().p(px(14.0)).flex().flex_col().gap(px(12.0)).child(body))
        .into_any_element()
}

fn render_inductor_tab(
    snap: &WorkspaceSnapshot,
    on_dismiss_stale: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_title("INDUCTOR STATUS"))
        .child(
            panel_card()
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
                                .child(snap.status_label()),
                        )
                        .child(chip(format!("{} workers", snap.active_worker_count()))),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(
                            snap.inductor_url
                                .clone()
                                .unwrap_or_else(|| "Detached".to_owned()),
                        ),
                ),
        );

    if let Some(notice) = &snap.stale_notice {
        if !snap.stale_ignored {
            col = col.child(
                panel_card()
                    .p(px(12.0))
                    .border_color(theme::status_warn())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(badge("Stale Detected", theme::status_warn()))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_secondary())
                            .child(notice.clone()),
                    )
                    .child(
                        div()
                            .id("insp-dismiss-stale")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(theme::bg_elevated())
                            .text_size(px(11.0))
                            .text_color(theme::text_primary())
                            .cursor_pointer()
                            .on_click(on_dismiss_stale)
                            .child("Ignore"),
                    ),
            );
        }
    }

    col.into_any_element()
}

fn render_worker_tab(
    worker: Option<&WorkerSummary>,
    on_recheck: impl Fn(String, &mut gpui::App) + 'static,
    on_drain: impl Fn(String, &mut gpui::App) + 'static,
    on_chain_action: impl Fn(ChainAction, &mut gpui::App) + 'static,
) -> AnyElement {
    let Some(w) = worker else {
        return div()
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child("Select a worker node in Fleet to inspect its Priority Chain, capabilities, and auto-off policy.")
            .into_any_element();
    };
    let id_recheck = w.worker_id.clone();
    let id_drain = w.worker_id.clone();
    let total_entries = w.priority_chain.entries.len();
    let on_chain = std::rc::Rc::new(on_chain_action);
    let mut chain_col = div().flex().flex_col().gap(px(5.0));
    for (idx, entry) in w.priority_chain.entries.iter().enumerate() {
        let (state_label, state_color, is_unavailable) = match &entry.state {
            TaskState::Active => ("Active", theme::status_ok(), false),
            TaskState::Disabled => ("Off", theme::status_idle(), false),
            TaskState::Unavailable { reason } => (reason.as_str(), theme::status_warn(), true),
        };
        let wid_up = w.worker_id.clone();
        let wid_dn = w.worker_id.clone();
        let wid_tg = w.worker_id.clone();
        let step_up = entry.step.clone();
        let step_dn = entry.step.clone();
        let step_tg = entry.step.clone();
        let cb_up = on_chain.clone();
        let cb_dn = on_chain.clone();
        let cb_tg = on_chain.clone();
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
                    .on_click(move |_, _, app| {
                        cb_up(
                            ChainAction::MoveUp {
                                worker_id: wid_up.clone(),
                                step: step_up.clone(),
                            },
                            app,
                        );
                    })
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
                    .on_click(move |_, _, app| {
                        cb_dn(
                            ChainAction::MoveDown {
                                worker_id: wid_dn.clone(),
                                step: step_dn.clone(),
                            },
                            app,
                        );
                    })
                    .child("↓"),
            );
        }
        let state_badge = if is_unavailable {
            badge(state_label.to_owned(), state_color).into_any_element()
        } else {
            div()
                .id(gpui::SharedString::from(format!("pc-tg-{}", entry.step)))
                .cursor_pointer()
                .on_click(move |_, _, app| {
                    cb_tg(
                        ChainAction::Toggle {
                            worker_id: wid_tg.clone(),
                            step: step_tg.clone(),
                        },
                        app,
                    );
                })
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
                .child(badge(
                    if w.draining { "Draining" } else { "Active" },
                    if w.draining {
                        theme::status_warn()
                    } else {
                        theme::status_ok()
                    },
                )),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(
                    div()
                        .id("worker-recheck")
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(move |_, _, app| on_recheck(id_recheck.clone(), app))
                        .child("Re-check Caps"),
                )
                .child(
                    div()
                        .id("worker-drain")
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border())
                        .text_size(px(11.0))
                        .text_color(theme::text_secondary())
                        .cursor_pointer()
                        .on_click(move |_, _, app| on_drain(id_drain.clone(), app))
                        .child(if w.draining { "Resume" } else { "Drain" }),
                ),
        )
        .child(section_title("PRIORITY CHAIN"))
        .child(chain_col)
        .child(section_title("AUTO-OFF POLICY"))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(format!("{:?} · grace {}s", w.auto_off.mode, w.auto_off.grace_secs)),
        )
        .into_any_element()
}

fn render_logs_tab(
    snap: &WorkspaceSnapshot,
    filter: LogFilterLevel,
    on_filter: impl Fn(LogFilterLevel, &mut gpui::App) + 'static,
) -> AnyElement {
    let on_f = std::rc::Rc::new(on_filter);
    let mut filter_bar = div().flex().items_center().gap(px(4.0));
    for lvl in [
        LogFilterLevel::All,
        LogFilterLevel::WarnPlus,
        LogFilterLevel::ErrorOnly,
    ] {
        let active = filter == lvl;
        let cb = on_f.clone();
        filter_bar = filter_bar.child(
            div()
                .id(gpui::SharedString::from(format!("log-flt-{}", lvl.label())))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .bg(if active {
                    theme::bg_elevated()
                } else {
                    theme::bg_surface()
                })
                .border_1()
                .border_color(if active {
                    theme::accent()
                } else {
                    theme::border()
                })
                .text_size(px(10.0))
                .text_color(if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .cursor_pointer()
                .on_click(move |_, _, app| cb(lvl, app))
                .child(lvl.label()),
        );
    }

    let mut list = div().flex().flex_col().gap(px(5.0));
    let mut shown = 0usize;
    for rec in snap.logs.iter().rev() {
        let keep = match filter {
            LogFilterLevel::All => true,
            LogFilterLevel::WarnPlus => matches!(rec.level, LogLevel::Warn | LogLevel::Error),
            LogFilterLevel::ErrorOnly => rec.level == LogLevel::Error,
        };
        if !keep {
            continue;
        }
        shown += 1;
        if shown > 40 {
            break;
        }
        let color = match rec.level {
            LogLevel::Error => theme::status_err(),
            LogLevel::Warn => theme::status_warn(),
            LogLevel::Info => theme::accent(),
            LogLevel::Debug => theme::status_idle(),
        };
        list = list.child(
            div()
                .p(px(8.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_dot(color))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(rec.kind.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(rec.message.clone()),
                ),
        );
    }
    let body: AnyElement = if shown == 0 {
        div()
            .text_size(px(11.0))
            .text_color(theme::text_muted())
            .child("No matching log events.")
            .into_any_element()
    } else {
        list.into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title("LIVE LOGS"))
                .child(filter_bar),
        )
        .child(body)
        .into_any_element()
}
