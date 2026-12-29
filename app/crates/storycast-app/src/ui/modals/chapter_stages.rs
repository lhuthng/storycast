//! Visual directed 18-step pipeline graph modal with canvas arrows, jump arcs, instrument badges, and BG3-style `T`-pin tooltips.

use std::collections::HashMap;

use crate::client::{
    ChapterStageEdge, ChapterStageSubstep, ChapterStages, ChapterSummary,
};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::state::{TaskStage, WorkspaceSnapshot};
use crate::theme;
use crate::ui::fleet::instrument_icon_for;
use crate::ui::inspectable::{step_status_style, InspectTarget, Inspectable, TooltipEntry, TooltipStack};
use crate::ui::modal::modal_shell;
use crate::ui::widgets::{badge, status_dot};
use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, Hsla, PathBuilder, Rgba, SharedString,
};

const GRAPH_W: f32 = 872.0;
const GRAPH_H: f32 = 522.0;
const NODE_W: f32 = 122.0;
const NODE_H: f32 = 42.0;
const MODAL_W: f32 = 912.0;
const MODAL_H: f32 = 670.0;

/// Converts a graph-local point `(gx, gy)` into a deterministic viewport anchor.
fn graph_anchor(window: &gpui::Window, gx: f32, gy: f32) -> gpui::Point<gpui::Pixels> {
    let vp = window.viewport_size();
    let vw = f32::from(vp.width);
    let vh = f32::from(vp.height);
    // modal_shell sizes to content height (~644px: 58px header + 32px body pad + 22px legend + 10px gap + 522px graph).
    const MODAL_RENDER_H: f32 = 644.0;
    const GRAPH_TOP_OFFSET: f32 = 108.0;
    let modal_left = ((vw - MODAL_W) * 0.5).max(24.0);
    let modal_top = ((vh - MODAL_RENDER_H) * 0.5).max(24.0);
    point(
        px(modal_left + 16.0 + gx),
        px(modal_top + GRAPH_TOP_OFFSET + gy),
    )
}

struct StageGroupBox {
    label: &'static str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    stage: TaskStage,
}

const STAGE_GROUPS: [StageGroupBox; 4] = [
    StageGroupBox {
        label: "CRAWL",
        x: 16.0,
        y: 16.0,
        w: 840.0,
        h: 84.0,
        stage: TaskStage::Crawl,
    },
    StageGroupBox {
        label: "DIGEST",
        x: 16.0,
        y: 124.0,
        w: 840.0,
        h: 264.0,
        stage: TaskStage::Digest,
    },
    StageGroupBox {
        label: "RENDER",
        x: 16.0,
        y: 414.0,
        w: 664.0,
        h: 92.0,
        stage: TaskStage::Speak,
    },
    StageGroupBox {
        label: "MIX",
        x: 700.0,
        y: 414.0,
        w: 156.0,
        h: 92.0,
        stage: TaskStage::Mix,
    },
];

/// Fixed 4-stage DAG layout covering all 18 steps inside 4 distinct stage boxes.
fn node_layout(step: &str) -> Option<(f32, f32)> {
    let (x, y) = match step {
        // CRAWL box
        "crawl.discover" => (34.0, 44.0),
        "crawl.fetch" => (204.0, 44.0),
        "crawl.extract" => (374.0, 44.0),
        "crawl.clean" => (544.0, 44.0),

        // DIGEST box (top internal row)
        "digest.translate" => (34.0, 178.0),
        "digest.repair" => (198.0, 178.0),
        "digest.judge" => (362.0, 178.0),
        "digest.prepare" => (526.0, 178.0),
        "digest.bible" => (690.0, 178.0),

        // DIGEST box (bottom internal row)
        "digest.attribution" => (34.0, 316.0),
        "digest.staging" => (198.0, 316.0),
        "digest.sound" => (362.0, 316.0),
        "digest.assemble" => (526.0, 316.0),

        // RENDER box
        "render.cast" => (34.0, 448.0),
        "render.lines" => (198.0, 448.0),
        "render.speak" => (362.0, 448.0),
        "render.sound" => (526.0, 448.0),

        // MIX box
        "merge.mix" => (717.0, 448.0),
        _ => return None,
    };
    Some((x, y))
}

const ALL_STEP_NAMES: [&str; 18] = [
    "crawl.discover",
    "crawl.fetch",
    "crawl.extract",
    "crawl.clean",
    "digest.translate",
    "digest.repair",
    "digest.judge",
    "digest.prepare",
    "digest.bible",
    "digest.attribution",
    "digest.staging",
    "digest.sound",
    "digest.assemble",
    "render.cast",
    "render.lines",
    "render.speak",
    "render.sound",
    "merge.mix",
];

pub fn render_chapter_stages_modal(
    chapter: &ChapterSummary,
    stages: Option<&ChapterStages>,
    loading: bool,
    tooltips: &TooltipStack,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let title = if chapter.title.is_empty() {
        format!("Chapter #{} · Pipeline Graph", chapter.ordinal)
    } else {
        format!("#{} {} · Pipeline Graph", chapter.ordinal, chapter.title)
    };
    let subtitle = Some(SharedString::from(
        "Hover any node, instrument badge, or jump arc · Press T to lock · Esc to unlock",
    ));

    // Avoid flashing an approximate fallback graph while the real `/stages` payload is in flight.
    if stages.is_none() && loading {
        let placeholder = div()
            .w(px(GRAPH_W))
            .h(px(GRAPH_H))
            .rounded(px(10.0))
            .bg(theme::bg_base())
            .border_1()
            .border_color(theme::border())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(icon_colored("layers", 22.0, theme::accent()))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .child("Loading pipeline graph…"),
            );
        return modal_shell(
            "chapter-stages-modal",
            MODAL_W,
            MODAL_H,
            "layers",
            Tone::Accent,
            title,
            subtitle,
            placeholder.into_any_element(),
            None,
            dispatch,
        );
    }

    let steps_list: Vec<ChapterStageSubstep> = build_step_list(chapter, stages, snap);
    let edges_list: Vec<ChapterStageEdge> = build_edge_list(stages);
    let step_map: HashMap<String, ChapterStageSubstep> = steps_list
        .iter()
        .map(|s| (s.step.clone(), s.clone()))
        .collect();

    // Paint all directed `next` arrows and curved `jump` arcs on a single static canvas.
    let edges_for_paint = edges_list.clone();
    let status_for_paint: HashMap<String, String> = steps_list
        .iter()
        .map(|s| (s.step.clone(), s.status.clone()))
        .collect();
    let edge_canvas = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            // Paint 4 rounded dashed stage containers first so edges sit cleanly on top.
            for g in &STAGE_GROUPS {
                let col = g.stage.color();
                let dash_col = Rgba {
                    r: col.r,
                    g: col.g,
                    b: col.b,
                    a: 0.42,
                };
                paint_dashed_rounded_rect(
                    window,
                    ox + g.x,
                    oy + g.y,
                    g.w,
                    g.h,
                    12.0,
                    dash_col,
                    1.25,
                );
            }
            for edge in &edges_for_paint {
                let (Some((fx, fy)), Some((tx, ty))) =
                    (node_layout(&edge.from), node_layout(&edge.to))
                else {
                    continue;
                };
                if edge.kind == "jump" {
                    let (ctrl_x, ctrl_y, start, end) = jump_curve(fx, fy, tx, ty);
                    paint_quad_arrow(
                        window,
                        ox + start.0,
                        oy + start.1,
                        ox + ctrl_x,
                        oy + ctrl_y,
                        ox + end.0,
                        oy + end.1,
                        theme::status_warn(),
                        1.75,
                    );
                } else {
                    let done = status_for_paint
                        .get(&edge.from)
                        .is_some_and(|s| s == "done" || s == "active");
                    let col = if done {
                        stage_color_for_step(&edge.to)
                    } else {
                        theme::border_strong()
                    };
                    if (fy - ty).abs() < 1.0 {
                        let gap = tx - (fx + NODE_W);
                        if gap > 90.0 {
                            // Same-row bypass over a skipped step (e.g. repair -> prepare over judge):
                            // route cleanly above the skipped node so it never cuts through it.
                            let sx = ox + fx + NODE_W * 0.65;
                            let sy = oy + fy - 2.0;
                            let ex = ox + tx + NODE_W * 0.35;
                            let ey = oy + ty - 2.0;
                            paint_quad_arrow(
                                window,
                                sx,
                                sy,
                                (sx + ex) * 0.5,
                                oy + fy - 34.0,
                                ex,
                                ey,
                                col,
                                1.8,
                            );
                        } else {
                            // Adjacent same-row straight horizontal arrow.
                            paint_line_arrow(
                                window,
                                ox + fx + NODE_W + 2.0,
                                oy + fy + NODE_H * 0.5,
                                ox + tx - 3.0,
                                oy + ty + NODE_H * 0.5,
                                col,
                                1.8,
                            );
                        }
                    } else {
                        // Cross-row orthogonal elbow arrow routed cleanly through the stage/row gutter.
                        let x0 = ox + fx + NODE_W * 0.5;
                        let y0 = oy + fy + NODE_H + 2.0;
                        let x1 = ox + tx + NODE_W * 0.5;
                        let y1 = oy + ty - 3.0;
                        let mid_y = if fy < 100.0 && ty > 120.0 {
                            oy + 112.0 // gutter between CRAWL and DIGEST boxes
                        } else if fy < 380.0 && ty > 400.0 {
                            oy + 401.0 // gutter between DIGEST and RENDER boxes
                        } else {
                            oy + fy + NODE_H + (ty - (fy + NODE_H)) * 0.5
                        };
                        paint_polyline_arrow(
                            window,
                            &[(x0, y0), (x0, mid_y), (x1, mid_y), (x1, y1)],
                            col,
                            1.6,
                        );
                    }
                }
            }
        },
    )
    .absolute()
    .inset_0();

    // Build the graph surface with stage row labels, canvas arrows, minimal step nodes, and jump pills.
    let mut graph = div()
        .relative()
        .w(px(GRAPH_W))
        .h(px(GRAPH_H))
        .rounded(px(10.0))
        .bg(theme::bg_base())
        .border_1()
        .border_color(theme::border())
        .child(edge_canvas);

    // Stage group title pills sitting cleanly on the top-left edge of each dashed rectangle.
    for g in &STAGE_GROUPS {
        let col = g.stage.color();
        graph = graph.child(
            div()
                .absolute()
                .left(px(g.x + 12.0))
                .top(px(g.y - 8.0))
                .px(px(7.0))
                .py(px(1.5))
                .rounded(px(999.0))
                .bg(theme::bg_base())
                .border_1()
                .border_color(Rgba {
                    r: col.r,
                    g: col.g,
                    b: col.b,
                    a: 0.45,
                })
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(status_dot(col))
                .child(
                    div()
                        .text_size(px(9.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_secondary())
                        .child(g.label),
                ),
        );
    }

    // Minimal step nodes with corner instrument badges.
    for name in ALL_STEP_NAMES {
        let Some((nx, ny)) = node_layout(name) else {
            continue;
        };
        let Some(sub) = step_map.get(name) else {
            continue;
        };
        let node_jumps: Vec<ChapterStageEdge> = edges_list
            .iter()
            .filter(|e| e.kind == "jump" && (e.from == sub.step || e.to == sub.step))
            .cloned()
            .collect();
        let highlighted = is_target_highlighted(tooltips, &format!("step:{}", sub.step));
        graph = graph.child(render_graph_node(
            &chapter.id,
            chapter.ordinal,
            sub,
            node_jumps,
            nx,
            ny,
            highlighted,
            tooltips,
            dispatch,
        ));
    }

    // Compact hoverable jump pills at the apex of each jump arc.
    for edge in edges_list.iter().filter(|e| e.kind == "jump") {
        let (Some((fx, fy)), Some((tx, ty))) = (node_layout(&edge.from), node_layout(&edge.to))
        else {
            continue;
        };
        let (ctrl_x, ctrl_y, start, end) = jump_curve(fx, fy, tx, ty);
        let mx = 0.25 * start.0 + 0.5 * ctrl_x + 0.25 * end.0;
        let my = 0.25 * start.1 + 0.5 * ctrl_y + 0.25 * end.1;
        let target = InspectTarget::Jump { edge: edge.clone() };
        let tid = target.inspect_id();
        let active = is_target_highlighted(tooltips, &tid);
        let d = dispatch.clone();
        let label = format!("↺ ×{}", edge.times.unwrap_or(1));
        graph = graph.child(
            div()
                .id(SharedString::from(format!("jump-pill-{}-{}", edge.from, edge.to)))
                .absolute()
                .left(px(mx - 20.0))
                .top(px(my - 9.0))
                .px(px(5.0))
                .py(px(1.5))
                .rounded(px(999.0))
                .bg(if active {
                    theme::status_warn()
                } else {
                    theme::bg_elevated()
                })
                .border_1()
                .border_color(theme::status_warn())
                .text_size(px(9.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if active {
                    theme::bg_base()
                } else {
                    theme::status_warn()
                })
                .cursor_pointer()
                .on_hover(move |hovered, window, app| {
                    if *hovered {
                        d.emit(
                            AppAction::HoverInspect(Some(TooltipEntry {
                                target: target.clone(),
                                pos: graph_anchor(window, mx, my + 9.0),
                                depth: 0,
                            })),
                            app,
                        );
                    } else {
                        d.emit(AppAction::ClearHoverInspect(tid.clone()), app);
                    }
                })
                .child(label),
        );
    }

    // Compact legend bar above the graph (fixed height so swapping text/badge never shifts the graph).
    let legend = div()
        .h(px(22.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(legend_item(theme::status_ok(), "Done"))
                .child(legend_item(theme::status_warn(), "Running / Jump"))
                .child(legend_item(theme::status_err(), "Failed"))
                .child(legend_item(theme::text_muted(), "Pending")),
        )
        .child(if loading {
            badge("Syncing graph…", theme::status_warn()).into_any_element()
        } else if !tooltips.pinned.is_empty() {
            badge(
                format!("{} pinned · Esc to pop", tooltips.pinned.len()),
                theme::accent(),
            )
            .into_any_element()
        } else {
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child("18 steps · Press T while hovering to pin details")
                .into_any_element()
        });

    let body = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(legend)
        .child(graph);

    modal_shell(
        "chapter-stages-modal",
        912.0,
        670.0,
        "layers",
        Tone::Accent,
        title,
        subtitle,
        body.into_any_element(),
        None,
        dispatch,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_graph_node(
    chapter_id: &str,
    ordinal: usize,
    sub: &ChapterStageSubstep,
    jumps: Vec<ChapterStageEdge>,
    x: f32,
    y: f32,
    highlighted: bool,
    tooltips: &TooltipStack,
    dispatch: &Dispatch,
) -> AnyElement {
    let (status_col, _) = step_status_style(&sub.status);
    let accent = stage_color_for_step(&sub.step);
    let short_name = sub
        .step
        .split_once('.')
        .map(|(_, s)| s)
        .unwrap_or(&sub.step);
    let standalone = sub.step == "crawl.discover" || sub.step == "render.cast";
    let skipped = sub.status == "skipped";

    let border_col = if highlighted {
        theme::accent()
    } else if sub.status == "active" {
        accent
    } else if sub.status == "failed" {
        theme::status_err()
    } else if sub.status == "done" {
        theme::status_ok()
    } else if sub.status == "stale" {
        theme::status_warn()
    } else if skipped {
        theme::border()
    } else {
        theme::border_strong()
    };

    let target = InspectTarget::Step {
        chapter_id: chapter_id.to_owned(),
        ordinal,
        step: sub.clone(),
        jumps,
    };
    let tid = target.inspect_id();
    let d_node = dispatch.clone();

    let mut inner = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(status_dot(status_col))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(short_name.to_owned()),
                ),
        );

    let sub_line = if skipped {
        "skipped".to_owned()
    } else if sub.total > 0 {
        format!("{}/{}", sub.completed, sub.total)
    } else if standalone {
        "book-level".to_owned()
    } else if !sub.kind.is_empty() {
        sub.kind.clone()
    } else {
        String::new()
    };
    if !sub_line.is_empty() {
        inner = inner.child(
            div()
                .pl(px(11.0))
                .text_size(px(9.0))
                .text_color(theme::text_muted())
                .child(sub_line),
        );
    }

    let mut wrapper = div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(NODE_W))
        .h(px(NODE_H))
        .child(
            div()
                .id(SharedString::from(format!("graph-node-{}", sub.step)))
                .size_full()
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(if highlighted {
                    theme::bg_hover()
                } else if standalone || skipped {
                    theme::bg_surface()
                } else {
                    theme::bg_elevated()
                })
                .opacity(if skipped && !highlighted { 0.48 } else { 1.0 })
                .border_1()
                .border_color(border_col)
                .flex()
                .items_center()
                .cursor_pointer()
                .on_hover(move |hovered, window, app| {
                    if *hovered {
                        d_node.emit(
                            AppAction::HoverInspect(Some(TooltipEntry {
                                target: target.clone(),
                                pos: graph_anchor(window, x + NODE_W * 0.5, y + NODE_H),
                                depth: 0,
                            })),
                            app,
                        );
                    } else {
                        d_node.emit(AppAction::ClearHoverInspect(tid.clone()), app);
                    }
                })
                .child(inner),
        );

    // Compact instrument icon badges tucked on the top-right corner of the node.
    let mut workers: Vec<(String, bool)> = sub
        .active_workers
        .iter()
        .map(|w| (w.clone(), true))
        .collect();
    if workers.is_empty() {
        if let Some(w) = &sub.worker {
            workers.push((w.clone(), false));
        }
    }
    if !workers.is_empty() {
        let mut badge_row = div()
            .absolute()
            .top(px(-10.0))
            .right(px(-6.0))
            .flex()
            .items_center()
            .gap(px(3.0));
        for (alias, active) in workers.into_iter().take(3) {
            let tint = if active { accent } else { theme::text_secondary() };
            let w_target = InspectTarget::Worker {
                alias: alias.clone(),
            };
            let w_tid = w_target.inspect_id();
            let w_active = is_target_highlighted(tooltips, &w_tid);
            let d_w = dispatch.clone();
            badge_row = badge_row.child(
                div()
                    .id(SharedString::from(format!(
                        "graph-worker-{}-{alias}",
                        sub.step
                    )))
                    .w(px(21.0))
                    .h(px(21.0))
                    .rounded_full()
                    .bg(if w_active {
                        theme::bg_hover()
                    } else {
                        theme::bg_surface()
                    })
                    .border_1()
                    .border_color(if active || w_active {
                        tint
                    } else {
                        theme::border_strong()
                    })
                    .shadow_sm()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_hover(move |hovered, window, app| {
                        if *hovered {
                            d_w.emit(
                                AppAction::HoverInspect(Some(TooltipEntry {
                                    target: w_target.clone(),
                                    pos: graph_anchor(window, x + NODE_W - 4.0, y + 11.0),
                                    depth: 0,
                                })),
                                app,
                            );
                        } else {
                            d_w.emit(AppAction::ClearHoverInspect(w_tid.clone()), app);
                        }
                    })
                    .child(icon_colored(instrument_icon_for(&alias), 11.0, tint)),
            );
        }
        wrapper = wrapper.child(badge_row);
    }

    wrapper.into_any_element()
}

fn legend_item(col: Rgba, label: &'static str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(status_dot(col))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child(label),
        )
        .into_any_element()
}

fn is_target_highlighted(tooltips: &TooltipStack, id: &str) -> bool {
    tooltips
        .hovered
        .as_ref()
        .is_some_and(|e| e.target.inspect_id() == id)
        || tooltips
            .pinned
            .iter()
            .any(|e| e.target.inspect_id() == id)
}

/// Computes quadratic Bezier `(ctrl_x, ctrl_y, start, end)` for a jump arc.
fn jump_curve(fx: f32, fy: f32, tx: f32, ty: f32) -> (f32, f32, (f32, f32), (f32, f32)) {
    if (fy - ty).abs() < 1.0 {
        // Same-row backward jump: clean arc above the row.
        let start = (fx + NODE_W * 0.45, fy - 2.0);
        let end = (tx + NODE_W * 0.55, ty - 2.0);
        let ctrl_x = (start.0 + end.0) * 0.5;
        let ctrl_y = fy - 42.0;
        (ctrl_x, ctrl_y, start, end)
    } else {
        // Cross-row backward jump (e.g. digest.attribution -> digest.bible): smooth arc through gutter.
        let start = (fx + NODE_W * 0.72, fy - 2.0);
        let end = (tx + NODE_W * 0.25, ty + NODE_H + 2.0);
        let ctrl_x = (start.0 + end.0) * 0.5 + 36.0;
        let ctrl_y = (start.1 + end.1) * 0.5 - 12.0;
        (ctrl_x, ctrl_y, start, end)
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_dashed_rounded_rect(
    window: &mut gpui::Window,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    col: Rgba,
    width: f32,
) {
    let r = r.min(w * 0.5).min(h * 0.5);
    let mut pts: Vec<(f32, f32)> = Vec::new();
    let corners = [
        (x + w - r, y + r, -std::f32::consts::FRAC_PI_2, 0.0),
        (x + w - r, y + h - r, 0.0, std::f32::consts::FRAC_PI_2),
        (x + r, y + h - r, std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (x + r, y + r, std::f32::consts::PI, std::f32::consts::PI * 1.5),
    ];
    for (cx, cy, a0, a1) in corners {
        for i in 0..=6 {
            let a = a0 + (a1 - a0) * (i as f32 / 6.0);
            pts.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    pts.push(pts[0]);

    let dash = 6.0_f32;
    let gap = 4.5_f32;
    let period = dash + gap;
    let mut dist = 0.0_f32;
    let c: Hsla = col.into();

    for seg in pts.windows(2) {
        let (x0, y0) = seg[0];
        let (x1, y1) = seg[1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let seg_len = (dx * dx + dy * dy).sqrt();
        if seg_len < 0.01 {
            continue;
        }
        let mut s = 0.0_f32;
        while s < seg_len {
            let phase = (dist + s) % period;
            if phase < dash {
                let draw = (dash - phase).min(seg_len - s);
                let t0 = s / seg_len;
                let t1 = (s + draw) / seg_len;
                let mut b = PathBuilder::stroke(px(width));
                b.move_to(point(px(x0 + dx * t0), px(y0 + dy * t0)));
                b.line_to(point(px(x0 + dx * t1), px(y0 + dy * t1)));
                if let Ok(path) = b.build() {
                    window.paint_path(path, c);
                }
                s += draw;
            } else {
                s += (period - phase).min(seg_len - s);
            }
        }
        dist += seg_len;
    }
}

fn paint_line_arrow(
    window: &mut gpui::Window,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    col: Rgba,
    width: f32,
) {
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(point(px(x0), px(y0)));
    b.line_to(point(px(x1), px(y1)));
    let c: Hsla = col.into();
    if let Ok(path) = b.build() {
        window.paint_path(path, c);
    }
    paint_arrowhead(window, x0, y0, x1, y1, col, width);
}

fn paint_polyline_arrow(
    window: &mut gpui::Window,
    pts: &[(f32, f32)],
    col: Rgba,
    width: f32,
) {
    if pts.len() < 2 {
        return;
    }
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(point(px(pts[0].0), px(pts[0].1)));
    for &(x, y) in &pts[1..] {
        b.line_to(point(px(x), px(y)));
    }
    let c: Hsla = col.into();
    if let Ok(path) = b.build() {
        window.paint_path(path, c);
    }
    let a = pts[pts.len() - 2];
    let z = pts[pts.len() - 1];
    paint_arrowhead(window, a.0, a.1, z.0, z.1, col, width);
}

#[allow(clippy::too_many_arguments)]
fn paint_quad_arrow(
    window: &mut gpui::Window,
    x0: f32,
    y0: f32,
    cx: f32,
    cy: f32,
    x1: f32,
    y1: f32,
    col: Rgba,
    width: f32,
) {
    const STEPS: usize = 20;
    let mut pts = Vec::with_capacity(STEPS + 1);
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        let u = 1.0 - t;
        let x = u * u * x0 + 2.0 * u * t * cx + t * t * x1;
        let y = u * u * y0 + 2.0 * u * t * cy + t * t * y1;
        pts.push((x, y));
    }
    paint_polyline_arrow(window, &pts, col, width);
}

fn paint_arrowhead(
    window: &mut gpui::Window,
    from_x: f32,
    from_y: f32,
    tip_x: f32,
    tip_y: f32,
    col: Rgba,
    width: f32,
) {
    let ang = (tip_y - from_y).atan2(tip_x - from_x);
    let len = 6.5_f32;
    let spread = 0.52_f32;
    let lx = tip_x - len * (ang - spread).cos();
    let ly = tip_y - len * (ang - spread).sin();
    let rx = tip_x - len * (ang + spread).cos();
    let ry = tip_y - len * (ang + spread).sin();
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(point(px(lx), px(ly)));
    b.line_to(point(px(tip_x), px(tip_y)));
    b.line_to(point(px(rx), px(ry)));
    let c: Hsla = col.into();
    if let Ok(path) = b.build() {
        window.paint_path(path, c);
    }
}

fn stage_color_for_step(step: &str) -> Rgba {
    if step.starts_with("crawl.") {
        TaskStage::Crawl.color()
    } else if step.starts_with("digest.") {
        TaskStage::Digest.color()
    } else if step.starts_with("render.") {
        TaskStage::Speak.color()
    } else {
        TaskStage::Mix.color()
    }
}

fn build_step_list(
    ch: &ChapterSummary,
    stages: Option<&ChapterStages>,
    snap: &WorkspaceSnapshot,
) -> Vec<ChapterStageSubstep> {
    if let Some(st) = stages {
        if !st.steps.is_empty() {
            return st.steps.clone();
        }
        let flat: Vec<ChapterStageSubstep> = st
            .stages
            .iter()
            .flat_map(|s| s.substeps.iter().cloned())
            .collect();
        if !flat.is_empty() {
            return flat;
        }
    }
    let active = snap.chapter_active_stage.get(&ch.ordinal).copied();
    ALL_STEP_NAMES
        .iter()
        .map(|&name| {
            let stage = name.split('.').next().unwrap_or("crawl");
            let task_stage = TaskStage::from_step(name);
            let done = match stage {
                "crawl" => ch.crawled,
                "digest" => ch.digested,
                "render" => ch.spoken,
                "merge" => ch.mixed,
                _ => false,
            };
            let status = if active.is_some() && active == task_stage {
                "active"
            } else if ch.failed_step.as_deref() == Some(name) && snap.chapter_is_failed(ch) {
                "failed"
            } else if done {
                "done"
            } else {
                "pending"
            };
            ChapterStageSubstep {
                step: name.to_owned(),
                stage: stage.to_owned(),
                kind: String::new(),
                status: status.to_owned(),
                completed: 0,
                total: 0,
                failed: 0,
                stale: 0,
                active_workers: Vec::new(),
                worker: None,
                detail: None,
                next: default_next(name).map(str::to_owned),
                hooks: Vec::new(),
                functions: Vec::new(),
            }
        })
        .collect()
}

fn build_edge_list(stages: Option<&ChapterStages>) -> Vec<ChapterStageEdge> {
    if let Some(st) = stages {
        if !st.edges.is_empty() {
            return st.edges.clone();
        }
    }
    let mut edges = Vec::new();
    for &step in &ALL_STEP_NAMES {
        if let Some(next) = default_next(step) {
            edges.push(ChapterStageEdge {
                from: step.to_owned(),
                to: next.to_owned(),
                kind: "next".to_owned(),
                scope: None,
                times: None,
                declared_by: Vec::new(),
            });
        }
    }
    for (from, to, scope) in [
        ("digest.judge", "digest.repair", "chapter"),
        ("digest.attribution", "digest.bible", "chapter"),
        ("digest.staging", "digest.attribution", "part"),
    ] {
        edges.push(ChapterStageEdge {
            from: from.to_owned(),
            to: to.to_owned(),
            kind: "jump".to_owned(),
            scope: Some(scope.to_owned()),
            times: Some(1),
            declared_by: Vec::new(),
        });
    }
    edges
}

fn default_next(step: &str) -> Option<&'static str> {
    match step {
        "crawl.fetch" => Some("crawl.extract"),
        "crawl.extract" => Some("crawl.clean"),
        "crawl.clean" => Some("digest.translate"),
        "digest.translate" => Some("digest.repair"),
        "digest.repair" => Some("digest.judge"),
        "digest.judge" => Some("digest.prepare"),
        "digest.prepare" => Some("digest.bible"),
        "digest.bible" => Some("digest.attribution"),
        "digest.attribution" => Some("digest.staging"),
        "digest.staging" => Some("digest.sound"),
        "digest.sound" => Some("digest.assemble"),
        "digest.assemble" => Some("render.lines"),
        "render.lines" => Some("render.speak"),
        "render.speak" => Some("render.sound"),
        "render.sound" => Some("merge.mix"),
        _ => None,
    }
}
