//! Fleet worker node tiles with cute bold-stroke instrument icons and crisp stage indicators.

use super::TILE_SIZE;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::EntityRef;
use crate::icons::icon_colored;
use crate::state::{TaskStage, WorkerVisualState};
use crate::theme;
use bm_protocol::{ConfiguredWorker, WorkerSummary};
use gpui::{div, prelude::*, px, MouseButton, Rgba};

/// Deterministically assigns a cute rounded-stroke instrument icon to each worker alias.
pub(crate) fn instrument_icon_for(alias: &str) -> &'static str {
    const INSTRUMENTS: [&str; 5] = [
        "inst-violin",
        "inst-trumpet",
        "inst-piano",
        "inst-guitar",
        "inst-drum",
    ];
    let hash = alias
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    INSTRUMENTS[hash % INSTRUMENTS.len()]
}

pub(super) fn render_offline_worker_node(
    worker: &ConfiguredWorker,
    selected: bool,
    visual: Option<WorkerVisualState>,
    fill: Rgba,
    dispatch: &Dispatch,
) -> impl IntoElement {
    let (border_col, icon_col, label_col) = match visual {
        Some(WorkerVisualState::Provisioning) => (
            theme::status_warn(),
            theme::bg_base(),
            theme::bg_base(),
        ),
        Some(WorkerVisualState::Failed) => (
            theme::status_err(),
            theme::bg_base(),
            theme::bg_base(),
        ),
        None => (
            if selected {
                theme::text_primary()
            } else {
                theme::border_strong()
            },
            theme::text_muted(),
            theme::text_muted(),
        ),
    };
    let inst_icon = instrument_icon_for(&worker.alias);
    let is_provisioning = visual == Some(WorkerVisualState::Provisioning);
    let target = EntityRef::SavedWorker(worker.alias.clone());
    let mut node = div()
        .id(gpui::SharedString::from(format!("saved-{}", worker.alias)))
        .w(px(TILE_SIZE + 12.0))
        .h(px(TILE_SIZE + 12.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_click(dispatch.on_click(AppAction::Inspect(target.clone())));
    if !is_provisioning {
        let d = dispatch.clone();
        node = node.on_mouse_down(MouseButton::Right, move |ev, _, app| {
            d.emit(
                AppAction::OpenContextMenu {
                    target: target.clone(),
                    pos: ev.position,
                },
                app,
            );
        });
    }
    node.child(
        div()
            .w(px(TILE_SIZE))
            .h(px(TILE_SIZE))
            .px(px(6.0))
            .rounded(px(18.0))
            .bg(fill)
            .border_2()
            .border_color(border_col)
            .hover(|s| {
                if is_provisioning {
                    s
                } else if visual.is_some() {
                    s.opacity(0.9)
                } else {
                    s.bg(theme::bg_elevated()).border_color(theme::accent())
                }
            })
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .child(icon_colored(inst_icon, 24.0, icon_col))
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_center()
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(label_col)
                    .child(format!("@{}", worker.alias)),
            ),
    )
}

pub(super) fn render_worker_node(
    worker: &WorkerSummary,
    selected: bool,
    fill: Rgba,
    active_stage: Option<TaskStage>,
    active_count: usize,
    squash: (f32, f32),
    dispatch: &Dispatch,
) -> impl IntoElement {
    let online = worker.online;
    let standby_border = gpui::rgb(0x60a5fa);
    let inst_icon = instrument_icon_for(&worker.alias);
    let stage_col = active_stage.map(TaskStage::color);
    let border_col = if selected {
        theme::text_primary()
    } else if let Some(sc) = stage_col {
        sc
    } else if online {
        theme::border_strong()
    } else {
        standby_border
    };
    let (dw, dh) = squash;
    let tile = div()
        .w(px(TILE_SIZE + dw))
        .h(px(TILE_SIZE - dh))
        .px(px(6.0))
        .rounded(px(18.0))
        .bg(fill)
        .border_2()
        .border_color(border_col)
        .hover(|s| {
            if online {
                s.opacity(0.92)
            } else {
                s.bg(gpui::rgb(0x233246))
            }
        })
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(icon_colored(
            inst_icon,
            24.0,
            if online {
                theme::bg_base()
            } else {
                gpui::rgb(0x93c5fd)
            },
        ))
        .child(
            div()
                .w_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_center()
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if online {
                    theme::bg_base()
                } else {
                    gpui::rgb(0xcbd5e1)
                })
                .child(format!("@{}", worker.alias)),
        );

    let outer = TILE_SIZE + 12.0;
    let target = EntityRef::Worker(worker.worker_id.clone());
    let d_ctx = dispatch.clone();
    let target_ctx = target.clone();
    let mut wrapper = div()
        .id(gpui::SharedString::from(format!("worker-{}", worker.worker_id)))
        .relative()
        .w(px(outer))
        .h(px(outer))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_click(dispatch.on_click(AppAction::Inspect(target)))
        .on_mouse_down(MouseButton::Right, move |ev, _, app| {
            d_ctx.emit(
                AppAction::OpenContextMenu {
                    target: target_ctx.clone(),
                    pos: ev.position,
                },
                app,
            );
        })
        .child(tile);

    // Compact, consistent corner badge when the worker is actively executing jobs;
    // full task details live in the Worker Inspector.
    if online && (active_stage.is_some() || active_count > 0) {
        let badge_col = stage_col.unwrap_or_else(theme::status_ok);
        let jobs = active_count.max(worker.active_jobs).max(1);
        wrapper = wrapper.child(
            div()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .min_w(px(20.0))
                .h(px(20.0))
                .px(px(5.0))
                .rounded_full()
                .bg(badge_col)
                .border_2()
                .border_color(theme::bg_base())
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::bg_base())
                .child(if jobs > 1 {
                    jobs.to_string()
                } else {
                    "●".to_owned()
                }),
        );
    }

    wrapper
}
