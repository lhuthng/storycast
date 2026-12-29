//! Pannable visual Fleet schematic: Conductor coil, per-branch wires with
//! transient assignment flashes, orbiting task-colored worker glows, and
//! musical-note completion feedback.

mod log_panel;
mod nodes;

pub(crate) use nodes::instrument_icon_for;

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, Tone};
use crate::icons::icon_colored;
use crate::state::{
    FleetAnimState, FleetLogFilter, WorkerVisualState, WorkspaceSnapshot,
};
use crate::theme;
use crate::ui::widgets::{
    action_btn, badge, bm_missing_card, empty_state, panel_card, status_dot,
};
use bm_protocol::{ConfiguredWorker, PreflightFix, PreflightSeverity};
use gpui::{
    div, prelude::*, px, AnyElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Rgba,
};
use std::time::Instant;

pub(super) const TILE_SIZE: f32 = 76.0;
const TILE_GAP: f32 = 24.0;
const PITCH: f32 = TILE_SIZE + TILE_GAP; // 100px center-to-center
const SPINE_H: f32 = 28.0;
const STEM_H: f32 = 18.0;

#[allow(clippy::too_many_arguments)]
pub fn render_fleet(
    workspace_name: Option<&str>,
    loading_step: Option<&str>,
    starting_conductor: bool,
    snap: &WorkspaceSnapshot,
    anim: &FleetAnimState,
    selected_entity: Option<&EntityRef>,
    canvas_offset: Point<Pixels>,
    fleet_feed_open: bool,
    fleet_feed_tall: bool,
    fleet_log_filter: FleetLogFilter,
    fleet_log_scroll: &gpui::ScrollHandle,
    fleet_log_unread: usize,
    fleet_log_at_bottom: bool,
    dispatch: &Dispatch,
    on_pan_start: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_pan_move: impl Fn(&MouseMoveEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_pan_end: impl Fn(&MouseUpEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let Some(ws_name) = workspace_name else {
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
                    .on_click(dispatch.on_click(AppAction::OpenWorkspaceDialog))
                    .child(icon_colored("folder-open", 14.0, theme::text_primary()))
                    .child("Open"),
            )
            .into_any_element();
    };

    if let Some(step) = loading_step {
        return div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .p(px(24.0))
            .child(
                div()
                    .w(px(56.0))
                    .h(px(56.0))
                    .rounded(px(14.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::border_strong())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_colored("conductor", 32.0, theme::accent())),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::text_primary())
                    .child(ws_name.to_owned()),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .child(step.to_owned()),
            )
            .into_any_element();
    }

    let now = Instant::now();
    let cond_active = snap.conductor_online;
    let cond_connecting = snap.conductor_connecting || starting_conductor;
    let cond_busy_fill = cond_active || cond_connecting || snap.conductor_planning;
    let has_local = snap.workers.iter().any(|w| w.alias == "local");
    let cond_target = snap.conductor_target_color(starting_conductor);
    let cond_fill = anim.blended_color(FleetAnimState::CONDUCTOR_KEY, cond_target);

    let (cond_dw, cond_dh) = squash_deltas(anim.conductor_squash, now, 8.0, 5.0);
    let mut conductor_node = div()
        .id("node-conductor")
        .w(px(132.0))
        .h(px(82.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_click(dispatch.on_click(AppAction::Inspect(EntityRef::Conductor)));
    if !cond_connecting {
        let d = dispatch.clone();
        conductor_node = conductor_node.on_mouse_down(MouseButton::Right, move |ev, _, app| {
            d.emit(
                AppAction::OpenContextMenu {
                    target: EntityRef::Conductor,
                    pos: ev.position,
                },
                app,
            );
        });
    }
    let conductor_node = conductor_node.child(
        div()
            .w(px(120.0 + cond_dw))
            .h(px(76.0 - cond_dh))
            .rounded(px(16.0))
            .bg(cond_fill)
            .border_1()
            .border_color(if cond_busy_fill {
                cond_fill
            } else {
                theme::border_strong()
            })
            .hover(|s| {
                if cond_busy_fill {
                    s.opacity(0.9)
                } else {
                    s.bg(theme::bg_elevated()).border_color(theme::accent())
                }
            })
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .child(icon_colored(
                "conductor",
                30.0,
                if cond_busy_fill {
                    theme::bg_base()
                } else {
                    theme::text_secondary()
                },
            ))
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if cond_busy_fill {
                        theme::bg_base()
                    } else {
                        theme::text_secondary()
                    })
                    .child("Conductor"),
            ),
    );

    let add_label = if has_local { "Add" } else { "Local" };
    let add_worker_tile = div()
        .id("fleet-add-local-worker")
        .w(px(TILE_SIZE + 12.0))
        .h(px(TILE_SIZE + 12.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_click(dispatch.on_click(AppAction::OpenAddWorker))
        .child(
            div()
                .w(px(TILE_SIZE))
                .h(px(TILE_SIZE))
                .rounded(px(14.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border_strong())
                .hover(|s| s.bg(theme::bg_elevated()).border_color(theme::accent()))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .child(icon_colored("plus", 20.0, theme::text_secondary()))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text_muted())
                        .child(add_label),
                ),
        );

    enum OrderedWorker<'a> {
        Live(&'a bm_protocol::WorkerSummary),
        Offline(&'a ConfiguredWorker),
    }

    // Keep worker slot positions stable regardless of online/offline state.
    let mut ordered_workers: Vec<OrderedWorker<'_>> = Vec::new();
    for cw in &snap.configured_workers {
        if let Some(live) = snap.workers.iter().find(|w| w.alias == cw.alias) {
            ordered_workers.push(OrderedWorker::Live(live));
        } else {
            ordered_workers.push(OrderedWorker::Offline(cw));
        }
    }
    let mut extras: Vec<&bm_protocol::WorkerSummary> = snap
        .workers
        .iter()
        .filter(|w| !snap.configured_workers.iter().any(|cw| cw.alias == w.alias))
        .collect();
    extras.sort_by(|a, b| a.alias.cmp(&b.alias));
    for w in extras {
        ordered_workers.push(OrderedWorker::Live(w));
    }

    struct SlotMeta {
        alias: Option<String>,
        lit_color: Option<Rgba>,
        flash_color: Option<Rgba>,
        broken_link: bool,
    }
    let mut slots: Vec<SlotMeta> = Vec::new();
    for entry in &ordered_workers {
        match entry {
            OrderedWorker::Live(w) => {
                let flash = if w.online {
                    flash_color_for(anim, &w.alias, now)
                } else {
                    None
                };
                slots.push(SlotMeta {
                    alias: Some(w.alias.clone()),
                    lit_color: if w.online {
                        Some(flash.unwrap_or_else(theme::accent))
                    } else {
                        None
                    },
                    flash_color: flash,
                    broken_link: !w.online,
                });
            }
            OrderedWorker::Offline(saved) => {
                let lit = match snap.worker_states.get(&saved.alias).copied() {
                    Some(WorkerVisualState::Provisioning) => Some(theme::status_warn()),
                    Some(WorkerVisualState::Failed) => Some(theme::status_err()),
                    None => None,
                };
                slots.push(SlotMeta {
                    alias: Some(saved.alias.clone()),
                    lit_color: lit,
                    flash_color: None,
                    broken_link: false,
                });
            }
        }
    }
    slots.push(SlotMeta {
        alias: None,
        lit_color: None,
        flash_color: None,
        broken_link: false,
    });

    let node_count = slots.len();
    let outer_tile = TILE_SIZE + 12.0;
    let total_w = if node_count == 0 {
        outer_tile
    } else {
        (node_count as f32) * outer_tile + ((node_count - 1) as f32) * (TILE_GAP - 12.0)
    };
    let center_x = total_w * 0.5;
    let slot_x = |i: usize| -> f32 { (i as f32) * PITCH + outer_tile * 0.5 };

    let root_flash = slots.iter().rev().find_map(|s| s.flash_color);
    let spine_color = root_flash.unwrap_or_else(|| {
        if slots.iter().any(|s| s.lit_color.is_some()) {
            theme::accent()
        } else {
            theme::border_strong()
        }
    });

    let workers_section: AnyElement = if cond_active {
        let wire_h = SPINE_H + STEM_H;
        let mut harness = div()
            .relative()
            .w(px(total_w))
            .h(px(wire_h))
            .child(
                div()
                    .absolute()
                    .left(px(center_x - 1.0))
                    .top(px(0.0))
                    .w(px(2.0))
                    .h(px(SPINE_H))
                    .bg(spine_color),
            );

        let span_color_for = |range: std::ops::RangeInclusive<usize>| -> Rgba {
            let mut col = theme::border_strong();
            for j in range {
                if let Some(fc) = slots[j].flash_color {
                    return fc;
                }
                if let Some(c) = slots[j].lit_color {
                    col = c;
                }
            }
            col
        };

        for i in 0..node_count.saturating_sub(1) {
            let x0 = slot_x(i);
            let x1 = slot_x(i + 1);
            // When an even number of nodes straddles center_x, split into left/right halves
            // so each branch lights independently from the center spine.
            if x0 < center_x && x1 > center_x {
                let left_col = span_color_for(0..=i);
                let right_col = span_color_for((i + 1)..=(node_count - 1));
                harness = harness
                    .child(
                        div()
                            .absolute()
                            .left(px(x0 - 1.0))
                            .top(px(SPINE_H - 1.0))
                            .w(px((center_x - x0) + 2.0))
                            .h(px(2.0))
                            .bg(left_col),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(center_x - 1.0))
                            .top(px(SPINE_H - 1.0))
                            .w(px((x1 - center_x) + 2.0))
                            .h(px(2.0))
                            .bg(right_col),
                    );
            } else {
                let mid = (x0 + x1) * 0.5;
                let span_col = if mid < center_x {
                    span_color_for(0..=i)
                } else {
                    span_color_for((i + 1)..=(node_count - 1))
                };
                harness = harness.child(
                    div()
                        .absolute()
                        .left(px(x0 - 1.0))
                        .top(px(SPINE_H - 1.0))
                        .w(px((x1 - x0) + 2.0))
                        .h(px(2.0))
                        .bg(span_col),
                );
            }
        }

        for (i, slot) in slots.iter().enumerate() {
            let col = slot.lit_color.unwrap_or_else(theme::border_strong);
            if slot.broken_link {
                harness = harness
                    .child(
                        div()
                            .absolute()
                            .left(px(slot_x(i) - 1.0))
                            .top(px(SPINE_H))
                            .w(px(2.0))
                            .h(px(5.0))
                            .bg(theme::border_strong()),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(slot_x(i) - 1.0))
                            .top(px(SPINE_H + STEM_H - 5.0))
                            .w(px(2.0))
                            .h(px(5.0))
                            .bg(gpui::rgb(0x60a5fa)),
                    );
            } else {
                harness = harness.child(
                    div()
                        .absolute()
                        .left(px(slot_x(i) - 1.0))
                        .top(px(SPINE_H))
                        .w(px(2.0))
                        .h(px(STEM_H))
                        .bg(col),
                );
            }
        }

        for note in &anim.flying_notes {
            let Some(idx) = slots
                .iter()
                .position(|s| s.alias.as_deref() == Some(note.worker_alias.as_str()))
            else {
                continue;
            };
            let t = (now.duration_since(note.started_at).as_secs_f32() / FleetAnimState::NOTE_SECS)
                .clamp(0.0, 1.0);
            let (nx, ny) = point_along_wire(slot_x(idx), center_x, SPINE_H, STEM_H, t);
            let fill_icon = match note.icon {
                "note-eighth" => "note-eighth-fill",
                "note-quarter" => "note-quarter-fill",
                "note-beamed" => "note-beamed-fill",
                "note-whole" => "note-whole-fill",
                _ => "note-rest-fill",
            };
            harness = harness.child(
                div()
                    .absolute()
                    .left(px(nx - 10.0))
                    .top(px(ny - 10.0))
                    .w(px(20.0))
                    .h(px(20.0))
                    .child(
                        div()
                            .relative()
                            .w(px(20.0))
                            .h(px(20.0))
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon_colored(note.icon, 19.0, note.color)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon_colored(fill_icon, 19.0, gpui::rgb(0x090b0f))),
                            ),
                    ),
            );
        }

        let mut row = div()
            .w(px(total_w))
            .flex()
            .items_start()
            .justify_between();
        for entry in ordered_workers {
            match entry {
                OrderedWorker::Live(worker) => {
                    let selected = selected_entity.is_some_and(
                        |e| matches!(e, EntityRef::Worker(id) if id == &worker.worker_id),
                    );
                    let target_fill = snap.live_worker_target_color(worker);
                    let blended_fill = anim.blended_color(&worker.alias, target_fill);
                    let active_stage = if worker.online {
                        snap.worker_active_stage.get(&worker.alias).copied()
                    } else {
                        None
                    };
                    let active_count = snap
                        .worker_active_counts
                        .get(&worker.alias)
                        .copied()
                        .unwrap_or(worker.active_jobs);
                    let squash = squash_deltas(
                        anim.worker_squash.get(&worker.alias).copied(),
                        now,
                        6.0,
                        4.0,
                    );
                    row = row.child(nodes::render_worker_node(
                        worker,
                        selected,
                        blended_fill,
                        active_stage,
                        active_count,
                        squash,
                        dispatch,
                    ));
                }
                OrderedWorker::Offline(saved) => {
                    let selected = selected_entity.is_some_and(
                        |e| matches!(e, EntityRef::SavedWorker(a) if a == &saved.alias),
                    );
                    let vstate = snap.worker_states.get(&saved.alias).copied();
                    let target_fill = snap.offline_worker_target_color(&saved.alias);
                    let blended_fill = anim.blended_color(&saved.alias, target_fill);
                    row = row.child(nodes::render_offline_worker_node(
                        saved,
                        selected,
                        vstate,
                        blended_fill,
                        dispatch,
                    ));
                }
            }
        }
        row = row.child(add_worker_tile);

        div()
            .flex()
            .flex_col()
            .items_center()
            .child(harness)
            .child(row)
            .into_any_element()
    } else {
        div().into_any_element()
    };

    let log_panel = log_panel::render_log_panel(
        snap,
        fleet_feed_open,
        fleet_feed_tall,
        fleet_log_filter,
        fleet_log_scroll,
        fleet_log_unread,
        fleet_log_at_bottom,
        dispatch,
    );

    let mut canvas = div()
        .id("fleet-canvas")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, on_pan_start)
        .on_mouse_move(on_pan_move)
        .on_mouse_up(MouseButton::Left, on_pan_end)
        .child(
            div()
                .relative()
                .left(canvas_offset.x)
                .top(canvas_offset.y)
                .flex()
                .flex_col()
                .items_center()
                .child(conductor_node)
                .child(workers_section),
        );
    if snap.bm_missing || snap.preflight.as_ref().is_some_and(|r| !r.issues.is_empty()) {
        let mut banners: Vec<AnyElement> = Vec::new();
        if snap.bm_missing {
            let msg = snap.bm_missing_msg.as_deref().unwrap_or(
                "bm is not installed on this target — needed to run a conductor or worker.",
            );
            banners.push(
                bm_missing_card(
                    "fleet-bm-download",
                    msg,
                    snap.bm_downloading,
                    dispatch,
                )
                .into_any_element(),
            );
        }
        if let Some(banner) = render_preflight_banner(snap, dispatch) {
            banners.push(banner);
        }
        let mut column = div()
            .absolute()
            .top(px(12.0))
            .left(px(0.0))
            .right(px(0.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0));
        for banner in banners {
            column = column.child(banner);
        }
        canvas = canvas.child(column);
    }
    canvas.child(log_panel).into_any_element()
}

/// Compact banner listing each preflight issue with its one-click fixes.
fn render_preflight_banner(snap: &WorkspaceSnapshot, dispatch: &Dispatch) -> Option<AnyElement> {
    let report = snap.preflight.as_ref()?;
    if report.issues.is_empty() {
        return None;
    }
    let mut card = panel_card()
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(badge(
                    if report.ok {
                        "preflight"
                    } else {
                        "preflight blocked"
                    },
                    if report.ok {
                        theme::status_warn()
                    } else {
                        theme::status_err()
                    },
                ))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(report.registry_url.clone()),
                ),
        );
    for (issue_idx, issue) in report.issues.iter().enumerate() {
        let (color, tone) = match issue.severity {
            PreflightSeverity::Blocker => (theme::status_err(), Tone::Err),
            PreflightSeverity::Warning => (theme::status_warn(), Tone::Warn),
            PreflightSeverity::Info => (theme::text_muted(), Tone::Muted),
        };
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(status_dot(color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(11.0))
                    .text_color(theme::text_secondary())
                    .child(issue.message.clone()),
            );
        for (fix_idx, fix) in issue.fixes.iter().enumerate() {
            let (icon, label, action) = match fix {
                PreflightFix::InstallPack { kind, id, label } => (
                    "package",
                    label.clone(),
                    AppAction::PreflightInstallPack {
                        kind: *kind,
                        id: id.clone(),
                    },
                ),
                PreflightFix::UpdatePack { kind, id, label } => (
                    "refresh",
                    label.clone(),
                    AppAction::PreflightInstallPack {
                        kind: *kind,
                        id: id.clone(),
                    },
                ),
                PreflightFix::RemoveSetting {
                    setting,
                    value,
                    label,
                } => (
                    "trash",
                    label.clone(),
                    AppAction::RequestConfirm(Box::new(crate::ui::modal::ConfirmModalSpec {
                        title: "Remove workspace setting?".to_owned(),
                        message: format!("Remove {value:?} from workspace setting {setting:?}?"),
                        detail: None,
                        confirm_label: "Remove".to_owned(),
                        tone: Tone::Warn,
                        action: Box::new(AppAction::PreflightRemoveSetting {
                            setting: setting.clone(),
                            value: value.clone(),
                        }),
                    })),
                ),
            };
            row = row.child(action_btn(
                format!("preflight-fix-{issue_idx}-{fix_idx}"),
                icon,
                label,
                tone,
                dispatch,
                action,
            ));
        }
        card = card.child(row);
    }
    Some(card.into_any_element())
}

fn point_along_wire(worker_x: f32, center_x: f32, spine_h: f32, stem_h: f32, t: f32) -> (f32, f32) {
    let seg1 = stem_h;
    let seg2 = (center_x - worker_x).abs();
    let seg3 = spine_h;
    let total = (seg1 + seg2 + seg3).max(1.0);
    let mut dist = t * total;
    if dist <= seg1 {
        return (worker_x, spine_h + stem_h - dist);
    }
    dist -= seg1;
    if dist <= seg2 && seg2 > 0.01 {
        let dir = if center_x >= worker_x { 1.0 } else { -1.0 };
        return (worker_x + dir * dist, spine_h);
    }
    dist -= seg2;
    (center_x, (spine_h - dist).max(0.0))
}

fn squash_deltas(started: Option<Instant>, now: Instant, max_w: f32, max_h: f32) -> (f32, f32) {
    let Some(t0) = started else {
        return (0.0, 0.0);
    };
    let p = (now.duration_since(t0).as_secs_f32() / FleetAnimState::SQUASH_SECS).clamp(0.0, 1.0);
    let wave = (p * std::f32::consts::PI).sin() * (1.0 - p * 0.35);
    (wave * max_w, wave * max_h)
}

fn flash_color_for(anim: &FleetAnimState, alias: &str, now: Instant) -> Option<Rgba> {
    let flash = anim
        .wire_flashes
        .iter()
        .rev()
        .find(|f| f.worker_alias == alias)?;
    let p = (now.duration_since(flash.started_at).as_secs_f32() / FleetAnimState::FLASH_SECS)
        .clamp(0.0, 1.0);
    if p >= 1.0 {
        return None;
    }
    let white = gpui::rgb(0xffffff);
    let task = flash.stage.color();
    if p < 0.3 {
        Some(lerp_rgba(white, task, p / 0.3))
    } else {
        Some(lerp_rgba(task, theme::accent(), (p - 0.3) / 0.7))
    }
}

pub(super) fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}
