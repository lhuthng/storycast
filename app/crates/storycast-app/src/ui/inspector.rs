//! Right tabbed Inspector drawer: Inductor, Worker (Priority Chain), and Logs.

use crate::state::{InspectorTab, WorkspaceSnapshot};
use crate::theme;
use crate::ui::widgets::{badge, chip, panel_card, section_title, status_dot};
use bm_protocol::{LogLevel, TaskState, WorkerSummary};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_inspector(
    active_tab: InspectorTab,
    snap: &WorkspaceSnapshot,
    selected_worker: Option<&WorkerSummary>,
    on_select_tab: impl Fn(InspectorTab, &mut gpui::App) + 'static,
    on_dismiss_stale: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_recheck_worker: impl Fn(String, &mut gpui::App) + 'static,
    on_toggle_drain: impl Fn(String, &mut gpui::App) + 'static,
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
        .gap(px(4.0));
    for tab in tabs {
        let cb = on_tab.clone();
        let active = active_tab == tab;
        tab_bar = tab_bar.child(
            div()
                .id(gpui::SharedString::from(format!("insp-tab-{}", tab.label())))
                .px(px(10.0))
                .py(px(5.0))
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
                .cursor_pointer()
                .on_click(move |_, _, app| cb(tab, app))
                .child(tab.label()),
        );
    }

    let body: AnyElement = match active_tab {
        InspectorTab::Inductor => render_inductor_tab(snap, on_dismiss_stale),
        InspectorTab::Worker => {
            render_worker_tab(selected_worker, on_recheck_worker, on_toggle_drain)
        }
        InspectorTab::Logs => render_logs_tab(snap),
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
    let mut chain_col = div().flex().flex_col().gap(px(5.0));
    for (idx, entry) in w.priority_chain.entries.iter().enumerate() {
        let (state_label, state_color) = match &entry.state {
            TaskState::Active => ("Active", theme::status_ok()),
            TaskState::Disabled => ("Disabled", theme::status_idle()),
            TaskState::Unavailable { reason } => (reason.as_str(), theme::status_warn()),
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
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(format!("{}. {}", idx + 1, entry.step)),
                )
                .child(badge(state_label.to_owned(), state_color)),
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

fn render_logs_tab(snap: &WorkspaceSnapshot) -> AnyElement {
    if snap.logs.is_empty() {
        return div()
            .text_size(px(11.0))
            .text_color(theme::text_muted())
            .child("No structured log events yet.")
            .into_any_element();
    }
    let mut list = div().flex().flex_col().gap(px(5.0));
    for rec in snap.logs.iter().rev().take(40) {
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
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section_title("LIVE LOGS"))
        .child(list)
        .into_any_element()
}
