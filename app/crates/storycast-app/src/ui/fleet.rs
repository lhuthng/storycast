//! Fleet canvas: interactive Inductor <-> Workers topology view.

use crate::icons::icon_colored;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::widgets::{badge, chip, empty_state, panel_card, section_title, status_dot};
use bm_protocol::WorkerSummary;
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_fleet(
    workspace_name: Option<&str>,
    snap: &WorkspaceSnapshot,
    selected_worker_id: Option<&str>,
    on_open_workspace: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_start_local: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_select_inductor: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_select_worker: impl Fn(String, &mut gpui::App) + 'static,
) -> AnyElement {
    let Some(ws_name) = workspace_name else {
        return div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .p(px(24.0))
            .child(empty_state("network", "No workspace open"))
            .child(
                div()
                    .id("fleet-empty-open")
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::border_strong())
                    .hover(|s| s.bg(theme::bg_elevated()).border_color(theme::text_muted()))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::text_primary())
                    .cursor_pointer()
                    .on_click(on_open_workspace)
                    .child(icon_colored("folder-open", 14.0, theme::text_primary()))
                    .child("Open"),
            )
            .into_any_element();
    };

    let ind_color = if snap.inductor_online {
        if snap.is_running() {
            theme::status_ok()
        } else {
            theme::status_warn()
        }
    } else {
        theme::status_idle()
    };

    let header = div()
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
                        .text_size(px(16.0))
                        .text_color(theme::text_primary())
                        .child("Fleet"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(format!(
                            "{} · {} online worker(s)",
                            ws_name,
                            snap.active_worker_count()
                        )),
                ),
        )
        .child(
            div()
                .id("fleet-start-local")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(if snap.inductor_online {
                    theme::bg_elevated()
                } else {
                    theme::accent()
                })
                .border_1()
                .border_color(if snap.inductor_online {
                    theme::border()
                } else {
                    theme::accent()
                })
                .text_size(px(12.0))
                .text_color(if snap.inductor_online {
                    theme::text_primary()
                } else {
                    theme::bg_base()
                })
                .cursor_pointer()
                .on_click(on_start_local)
                .child(if snap.inductor_online {
                    "Refresh Fleet"
                } else {
                    "Start Local Inductor"
                }),
        );

    let inductor_node = panel_card()
        .id("node-inductor")
        .p(px(16.0))
        .w(px(320.0))
        .border_color(if snap.inductor_online {
            theme::border_strong()
        } else {
            theme::border()
        })
        .cursor_pointer()
        .on_click(on_select_inductor)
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
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(status_dot(ind_color))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme::text_primary())
                                .child("Inductor"),
                        ),
                )
                .child(badge(snap.status_label(), ind_color)),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(
                    snap.inductor_url
                        .clone()
                        .unwrap_or_else(|| "Not attached — click Start Local Inductor".to_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(chip(format!("{} chapters", snap.chapters.len())))
                .child(chip(format!(
                    "v{}",
                    snap.inductor_version.as_deref().unwrap_or("—")
                ))),
        );

    let connector = div()
        .h(px(28.0))
        .w(px(2.0))
        .bg(if snap.active_worker_count() > 0 {
            theme::accent()
        } else {
            theme::border()
        });

    let workers_area: AnyElement = if snap.workers.is_empty() {
        div()
            .w_full()
            .max_w(px(360.0))
            .child(empty_state("cpu", "No workers"))
            .into_any_element()
    } else {
        let mut grid = div().flex().flex_wrap().gap(px(12.0)).justify_center();
        let on_sel = std::rc::Rc::new(on_select_worker);
        for worker in &snap.workers {
            let selected = selected_worker_id == Some(worker.worker_id.as_str());
            let cb = on_sel.clone();
            grid = grid.child(render_worker_card(worker, selected, move |id, app| cb(id, app)));
        }
        grid.into_any_element()
    };

    div()
        .flex_1()
        .h_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(header)
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .child(section_title("ORCHESTRATOR"))
                .child(inductor_node)
                .child(connector)
                .child(section_title("WORKERS"))
                .child(workers_area),
        )
        .into_any_element()
}

fn render_worker_card(
    worker: &WorkerSummary,
    selected: bool,
    on_click: impl Fn(String, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let color = if !worker.online {
        theme::status_idle()
    } else if worker.draining {
        theme::status_warn()
    } else {
        theme::status_ok()
    };
    let status_text = if !worker.online {
        "Offline"
    } else if worker.draining {
        "Draining"
    } else {
        "Online"
    };
    let id = worker.worker_id.clone();
    let max_label = worker
        .max_jobs
        .map(|m| m.to_string())
        .unwrap_or_else(|| "∞".to_owned());

    let mut caps_row = div().flex().flex_wrap().gap(px(4.0));
    for cap in worker.capabilities.iter().take(4) {
        caps_row = caps_row.child(chip(cap.clone()));
    }
    if worker.capabilities.len() > 4 {
        caps_row = caps_row.child(chip(format!("+{}", worker.capabilities.len() - 4)));
    }

    panel_card()
        .id(gpui::SharedString::from(format!("worker-{}", worker.worker_id)))
        .w(px(250.0))
        .p(px(14.0))
        .border_color(if selected {
            theme::accent()
        } else {
            theme::border()
        })
        .hover(|s| s.bg(theme::bg_elevated()).border_color(theme::border_strong()))
        .cursor_pointer()
        .on_click(move |_, _, app| on_click(id.clone(), app))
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
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_dot(color))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme::text_primary())
                                .child(format!("@{}", worker.alias)),
                        ),
                )
                .child(badge(status_text, color)),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(format!("Load {}/{} · v{}", worker.active_jobs, max_label, worker.version)),
        )
        .child(caps_row)
}
