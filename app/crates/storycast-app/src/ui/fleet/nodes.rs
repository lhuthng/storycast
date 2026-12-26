//! Fleet worker node tiles (online, standby, offline/provisioning) with rotating conic-gradient glow.

use super::{lerp_rgba, TILE_SIZE};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::EntityRef;
use crate::icons::icon_colored;
use crate::state::WorkerVisualState;
use crate::theme;
use bm_protocol::{ConfiguredWorker, WorkerSummary};
use gpui::{canvas, div, point, prelude::*, px, BoxShadow, Hsla, MouseButton, PathBuilder, Rgba};

/// Deterministically assigns an orchestra instrument icon to each musician alias.
fn instrument_icon_for(alias: &str) -> &'static str {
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
            theme::border_strong(),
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
            .rounded(px(14.0))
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
            .child(icon_colored(inst_icon, 22.0, icon_col))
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
    ring: Option<(Rgba, f32)>,
    squash: (f32, f32),
    clock_secs: f64,
    dispatch: &Dispatch,
) -> impl IntoElement {
    let online = worker.online;
    let standby_border = gpui::rgb(0x60a5fa);
    let inst_icon = instrument_icon_for(&worker.alias);
    let border_col = if let Some((gc, ring_alpha)) = ring {
        lerp_rgba(
            if selected {
                theme::text_primary()
            } else {
                fill
            },
            Rgba {
                r: gc.r,
                g: gc.g,
                b: gc.b,
                a: 0.35,
            },
            ring_alpha,
        )
    } else if selected {
        theme::text_primary()
    } else if online {
        fill
    } else {
        standby_border
    };
    let (dw, dh) = squash;
    let mut tile = div()
        .w(px(TILE_SIZE + dw))
        .h(px(TILE_SIZE - dh))
        .px(px(6.0))
        .rounded(px(14.0))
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
            22.0,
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

    if let Some((gc, ring_alpha)) = ring {
        let glow_hsla: Hsla = Rgba {
            r: gc.r,
            g: gc.g,
            b: gc.b,
            a: 0.35 * ring_alpha,
        }
        .into();
        tile = tile.shadow(vec![BoxShadow {
            color: glow_hsla,
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(14.0),
            spread_radius: px(1.0),
        }]);
    }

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

    if let Some((gc, ring_alpha)) = ring {
        let head_angle = (clock_secs * 3.4).rem_euclid(std::f64::consts::TAU) as f32;
        let ring_w = TILE_SIZE + dw;
        let ring_h = TILE_SIZE - dh;
        let ring_canvas = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
                let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
                let pts = rounded_rect_ring_points(cx, cy, ring_w, ring_h, 14.0, 64);
                let n = pts.len();
                let white = gpui::rgb(0xffffff);
                let sweep = std::f32::consts::PI * 1.15;
                for i in 0..n {
                    let (x0, y0) = pts[i];
                    let (x1, y1) = pts[(i + 1) % n];
                    let mx = (x0 + x1) * 0.5 - cx;
                    let my = (y0 + y1) * 0.5 - cy;
                    let ang = my.atan2(mx);
                    let diff = (head_angle - ang).rem_euclid(std::f32::consts::TAU);
                    if diff > sweep {
                        continue;
                    }
                    let u = 1.0 - (diff / sweep);
                    let intensity = u * u * ring_alpha;
                    let col = if u > 0.82 {
                        lerp_rgba(gc, white, (u - 0.82) / 0.18)
                    } else {
                        gc
                    };
                    let mut glow_b = PathBuilder::stroke(px(7.0));
                    glow_b.move_to(point(px(x0), px(y0)));
                    glow_b.line_to(point(px(x1), px(y1)));
                    if let Ok(path) = glow_b.build() {
                        let c: Hsla = Rgba {
                            r: col.r,
                            g: col.g,
                            b: col.b,
                            a: intensity * 0.32,
                        }
                        .into();
                        window.paint_path(path, c);
                    }
                    let mut core_b = PathBuilder::stroke(px(2.6));
                    core_b.move_to(point(px(x0), px(y0)));
                    core_b.line_to(point(px(x1), px(y1)));
                    if let Ok(path) = core_b.build() {
                        let c: Hsla = Rgba {
                            r: col.r,
                            g: col.g,
                            b: col.b,
                            a: intensity.min(1.0),
                        }
                        .into();
                        window.paint_path(path, c);
                    }
                }
            },
        )
        .size_full();

        wrapper = wrapper.child(div().absolute().inset_0().child(ring_canvas));
    }

    wrapper
}

fn rounded_rect_ring_points(cx: f32, cy: f32, w: f32, h: f32, r: f32, n: usize) -> Vec<(f32, f32)> {
    let hw = w * 0.5;
    let hh = h * 0.5;
    let r = r.min(hw).min(hh);
    let straight_x = (w - 2.0 * r).max(0.0);
    let straight_y = (h - 2.0 * r).max(0.0);
    let corner_arc = std::f32::consts::FRAC_PI_2 * r;
    let perim = 2.0 * (straight_x + straight_y) + 4.0 * corner_arc;

    let sample = |mut d: f32| -> (f32, f32) {
        if d < straight_x {
            return (cx - hw + r + d, cy - hh);
        }
        d -= straight_x;
        if d < corner_arc {
            let a = -std::f32::consts::FRAC_PI_2 + (d / r);
            return (cx + hw - r + a.cos() * r, cy - hh + r + a.sin() * r);
        }
        d -= corner_arc;
        if d < straight_y {
            return (cx + hw, cy - hh + r + d);
        }
        d -= straight_y;
        if d < corner_arc {
            let a = d / r;
            return (cx + hw - r + a.cos() * r, cy + hh - r + a.sin() * r);
        }
        d -= corner_arc;
        if d < straight_x {
            return (cx + hw - r - d, cy + hh);
        }
        d -= straight_x;
        if d < corner_arc {
            let a = std::f32::consts::FRAC_PI_2 + (d / r);
            return (cx - hw + r + a.cos() * r, cy + hh - r + a.sin() * r);
        }
        d -= corner_arc;
        if d < straight_y {
            return (cx - hw, cy + hh - r - d);
        }
        d -= straight_y;
        let a = std::f32::consts::PI + (d / r);
        (cx - hw + r + a.cos() * r, cy - hh + r + a.sin() * r)
    };

    (0..n).map(|i| sample((i as f32 / n as f32) * perim)).collect()
}
