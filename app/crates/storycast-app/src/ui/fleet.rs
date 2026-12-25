//! Minimal visual Fleet schematic: Inductor coil icon + Worker instrument icons.

use crate::icons::icon_colored;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::widgets::{empty_state, status_dot};
use bm_protocol::WorkerSummary;
use gpui::{div, prelude::*, px, AnyElement};

#[allow(clippy::too_many_arguments)]
pub fn render_fleet(
    workspace_name: Option<&str>,
    snap: &WorkspaceSnapshot,
    selected_worker_id: Option<&str>,
    on_open_workspace: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_start_local: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_select_inductor: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_add_local_worker: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_select_worker: impl Fn(String, &mut gpui::App) + 'static,
) -> AnyElement {
    let Some(_ws_name) = workspace_name else {
        return div()
            .flex_1()
            .min_w_0()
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

    let ind_active = snap.inductor_online;
    let ind_color = if snap.is_running() {
        theme::status_ok()
    } else if snap.inductor_online {
        theme::accent()
    } else {
        theme::text_muted()
    };

    let inductor_node = div()
        .id("node-inductor")
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .on_click(if ind_active {
            Box::new(on_select_inductor)
                as Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>
        } else {
            Box::new(on_start_local)
        })
        .child(
            div()
                .w(px(116.0))
                .h(px(72.0))
                .rounded(px(16.0))
                .bg(if ind_active {
                    ind_color
                } else {
                    theme::bg_surface()
                })
                .border_1()
                .border_color(if ind_active {
                    ind_color
                } else {
                    theme::border_strong()
                })
                .hover(|s| {
                    if ind_active {
                        s.opacity(0.9)
                    } else {
                        s.bg(theme::bg_elevated()).border_color(theme::accent())
                    }
                })
                .flex()
                .items_center()
                .justify_center()
                .child(icon_colored(
                    "inductor",
                    56.0,
                    if ind_active {
                        theme::bg_base()
                    } else {
                        theme::text_secondary()
                    },
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(status_dot(ind_color))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if ind_active {
                            theme::text_primary()
                        } else {
                            theme::text_secondary()
                        })
                        .child("Inductor"),
                ),
        );

    let line_color = if snap.active_worker_count() > 0 {
        theme::accent()
    } else {
        theme::border()
    };

    let add_worker_tile = div()
        .id("fleet-add-local-worker")
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .on_click(on_add_local_worker)
        .child(
            div()
                .w(px(68.0))
                .h(px(68.0))
                .rounded(px(14.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border_strong())
                .hover(|s| s.bg(theme::bg_elevated()).border_color(theme::accent()))
                .flex()
                .items_center()
                .justify_center()
                .child(icon_colored("plus", 22.0, theme::text_secondary())),
        )
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child("Local"),
        );

    let workers_row: AnyElement = if ind_active {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(24.0));
        let on_sel = std::rc::Rc::new(on_select_worker);
        for worker in &snap.workers {
            let selected = selected_worker_id == Some(worker.worker_id.as_str());
            let cb = on_sel.clone();
            row = row.child(render_worker_node(worker, selected, move |id, app| cb(id, app)));
        }
        row.child(add_worker_tile).into_any_element()
    } else {
        div().into_any_element()
    };

    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .p(px(24.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(inductor_node)
        .child(if ind_active {
            div().h(px(36.0)).w(px(2.0)).bg(line_color)
        } else {
            div().h(px(0.0))
        })
        .child(workers_row)
        .into_any_element()
}

fn render_worker_node(
    worker: &WorkerSummary,
    selected: bool,
    on_click: impl Fn(String, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let active = worker.online && !worker.draining;
    let fill = if !worker.online {
        theme::bg_surface()
    } else if worker.draining {
        theme::status_warn()
    } else {
        theme::status_ok()
    };
    let dot_color = if !worker.online {
        theme::status_idle()
    } else if worker.draining {
        theme::status_warn()
    } else {
        theme::status_ok()
    };
    let id = worker.worker_id.clone();

    div()
        .id(gpui::SharedString::from(format!("worker-{}", worker.worker_id)))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .on_click(move |_, _, app| on_click(id.clone(), app))
        .child(
            div()
                .w(px(68.0))
                .h(px(68.0))
                .rounded(px(14.0))
                .bg(fill)
                .border_2()
                .border_color(if selected {
                    theme::text_primary()
                } else if active {
                    fill
                } else {
                    theme::border_strong()
                })
                .hover(|s| s.opacity(0.9))
                .flex()
                .items_center()
                .justify_center()
                .child(icon_colored(
                    "instrument",
                    28.0,
                    if worker.online {
                        theme::bg_base()
                    } else {
                        theme::text_muted()
                    },
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(status_dot(dot_color))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if worker.online {
                            theme::text_primary()
                        } else {
                            theme::text_muted()
                        })
                        .child(format!("@{}", worker.alias)),
                ),
        )
}
