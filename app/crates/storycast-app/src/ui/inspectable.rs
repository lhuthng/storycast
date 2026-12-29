//! Reusable BG3-style hover-and-pin (`T` to lock, `Esc` to pop one layer) inspectable tooltip system.

use crate::client::{ChapterStageEdge, ChapterStageSubstep, StepFunctionInfo};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::fleet::instrument_icon_for;
use crate::ui::modal::ConfirmModalSpec;
use crate::ui::widgets::{badge, chip, panel_card, status_dot};
use gpui::{div, prelude::*, px, AnyElement, MouseButton, Pixels, Point, SharedString, Size};

mod step_config;

/// Any UI item that can be hovered for a floating detail popover and pinned via `T`.
pub trait Inspectable {
    fn inspect_id(&self) -> String;
    fn render_inspect_body(
        &self,
        depth: usize,
        pinned: bool,
        snap: &WorkspaceSnapshot,
        dispatch: &Dispatch,
    ) -> AnyElement;
}

/// Concrete inspectable targets supported across modals and canvases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectTarget {
    Worker {
        alias: String,
    },
    Step {
        chapter_id: String,
        ordinal: usize,
        step: ChapterStageSubstep,
        jumps: Vec<ChapterStageEdge>,
    },
    Jump {
        edge: ChapterStageEdge,
    },
    Function(StepFunctionInfo),
}

/// One active floating tooltip (either currently hovered or pinned via `T`).
#[derive(Debug, Clone, PartialEq)]
pub struct TooltipEntry {
    pub target: InspectTarget,
    pub pos: Point<Pixels>,
    pub depth: usize,
}

/// Stack of BG3-style tooltips: one live hovered preview plus arbitrarily nested `T`-pinned cards.
#[derive(Debug, Clone, Default)]
pub struct TooltipStack {
    pub hovered: Option<TooltipEntry>,
    pub pinned: Vec<TooltipEntry>,
}

impl TooltipStack {
    pub fn set_hovered(&mut self, entry: Option<TooltipEntry>) {
        if let Some(ref next) = entry {
            // BG3 invariant: only items inside the active top-most level (`depth == pinned.len()`)
            // can be targeted; background or parent-level elements are ignored until unlocked.
            if next.depth != self.pinned.len() {
                return;
            }
            let id = next.target.inspect_id();
            if self.pinned.iter().any(|p| p.target.inspect_id() == id) {
                return;
            }
        }
        self.hovered = entry;
    }

    pub fn clear_hovered_if(&mut self, id: &str) {
        if self
            .hovered
            .as_ref()
            .is_some_and(|e| e.target.inspect_id() == id)
        {
            self.hovered = None;
        }
    }

    /// Pins the currently hovered tooltip onto the stack (`T` key). Returns `true` if something was pinned.
    pub fn pin_hovered(&mut self) -> bool {
        let Some(entry) = self.hovered.take() else {
            return false;
        };
        let id = entry.target.inspect_id();
        if self.pinned.iter().any(|p| p.target.inspect_id() == id) {
            return false;
        }
        self.pinned.push(entry);
        true
    }

    /// Unpins the top-most pinned tooltip (`Esc` key). Returns `true` if one was popped.
    pub fn pop_pinned(&mut self) -> bool {
        self.hovered = None;
        self.pinned.pop().is_some()
    }

    /// Unpins a specific pinned tooltip by id (and any deeper children above it).
    pub fn unpin_id(&mut self, id: &str) {
        if let Some(idx) = self.pinned.iter().position(|p| p.target.inspect_id() == id) {
            self.pinned.truncate(idx);
        }
        self.hovered = None;
    }

    pub fn clear(&mut self) {
        self.hovered = None;
        self.pinned.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.hovered.is_none() && self.pinned.is_empty()
    }
}

impl Inspectable for InspectTarget {
    fn inspect_id(&self) -> String {
        match self {
            InspectTarget::Worker { alias } => format!("worker:{alias}"),
            InspectTarget::Step { step, .. } => format!("step:{}", step.step),
            InspectTarget::Jump { edge } => format!("jump:{}->{}", edge.from, edge.to),
            InspectTarget::Function(f) => format!("fn:{}:{}", f.hook, f.id),
        }
    }

    fn render_inspect_body(
        &self,
        depth: usize,
        _pinned: bool,
        snap: &WorkspaceSnapshot,
        dispatch: &Dispatch,
    ) -> AnyElement {
        match self {
            InspectTarget::Worker { alias } => render_worker_body(alias, snap),
            InspectTarget::Step {
                chapter_id,
                ordinal,
                step,
                jumps,
            } => render_step_body(chapter_id, *ordinal, step, jumps, depth, snap, dispatch),
            InspectTarget::Jump { edge } => render_jump_body(edge, depth, dispatch),
            InspectTarget::Function(f) => render_function_body(f, dispatch),
        }
    }
}

/// Renders all pinned tooltips and the active hovered tooltip in a top-level viewport overlay.
pub fn render_tooltip_layer(
    stack: &TooltipStack,
    viewport: Size<Pixels>,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> Option<AnyElement> {
    if stack.is_empty() {
        return None;
    }
    let vw = f32::from(viewport.width).max(320.0);
    let vh = f32::from(viewport.height).max(240.0);

    let top_pinned_idx = stack.pinned.len().saturating_sub(1);
    let mut layer = div().absolute().inset_0();
    let mut prev_rect: Option<(f32, f32, f32)> = None;

    for (idx, entry) in stack.pinned.iter().enumerate() {
        let is_top_pinned = idx == top_pinned_idx;
        let (x, y, w) = compute_tooltip_rect(entry, prev_rect, vw, vh);
        prev_rect = Some((x, y, w));
        layer = layer.child(render_tooltip_card(
            entry,
            true,
            is_top_pinned,
            idx,
            x,
            y,
            w,
            snap,
            dispatch,
        ));
    }
    if let Some(entry) = &stack.hovered {
        let (x, y, w) = compute_tooltip_rect(entry, prev_rect, vw, vh);
        layer = layer.child(render_tooltip_card(
            entry,
            false,
            false,
            stack.pinned.len(),
            x,
            y,
            w,
            snap,
            dispatch,
        ));
    }
    Some(layer.into_any_element())
}

fn card_size_for(target: &InspectTarget) -> (f32, f32) {
    match target {
        InspectTarget::Worker { .. } => (268.0, 170.0),
        InspectTarget::Jump { .. } => (310.0, 160.0),
        InspectTarget::Step { .. } => (340.0, 290.0),
        InspectTarget::Function(_) => (300.0, 170.0),
    }
}

/// Deterministic placement: depth-0 anchors cleanly below its target; nested cards cascade side-by-side.
fn compute_tooltip_rect(
    entry: &TooltipEntry,
    parent: Option<(f32, f32, f32)>,
    vw: f32,
    vh: f32,
) -> (f32, f32, f32) {
    let (card_w, est_h) = card_size_for(&entry.target);
    let margin = 14.0;
    let (raw_x, raw_y) = if let Some((px_parent, py_parent, pw_parent)) = parent {
        // Nested card: dock cleanly to the right of the parent card (or left if near right edge).
        let right_x = px_parent + pw_parent + 10.0;
        let x = if right_x + card_w + margin <= vw {
            right_x
        } else {
            (px_parent - card_w - 10.0).max(margin)
        };
        (x, py_parent)
    } else {
        // Root card: center horizontally on the target's anchor and place below it with a clean 10px gap.
        let ax = f32::from(entry.pos.x);
        let ay = f32::from(entry.pos.y);
        let raw_x = ax - card_w * 0.5;
        let y = if ay + 10.0 + est_h + margin > vh {
            (ay - 42.0 - est_h - 10.0).max(margin)
        } else {
            ay + 10.0
        };
        (raw_x, y)
    };
    let x = raw_x.min((vw - card_w - margin).max(margin)).max(margin);
    let y = raw_y.min((vh - est_h - margin).max(margin)).max(margin);
    (x, y, card_w)
}

#[allow(clippy::too_many_arguments)]
fn render_tooltip_card(
    entry: &TooltipEntry,
    pinned: bool,
    is_top_pinned: bool,
    layer_idx: usize,
    x: f32,
    y: f32,
    card_w: f32,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {

    let id = entry.target.inspect_id();
    let d_close = dispatch.clone();
    let id_close = id.clone();

    let footer = if pinned {
        div()
            .pt(px(6.0))
            .border_t_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(badge("Pinned", theme::accent()))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child("Esc to unpin"),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("unpin-{id}-{layer_idx}")))
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(move |_, _, app| {
                        d_close.emit(AppAction::UnpinInspect(id_close.clone()), app);
                    })
                    .child(icon_colored("x", 10.0, theme::text_muted())),
            )
    } else {
        div()
            .pt(px(6.0))
            .border_t_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(chip("T"))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child("Press T to lock window"),
                    ),
            )
    };

    let mut card = panel_card()
        .w(px(card_w))
        .p(px(11.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .bg(theme::bg_elevated())
        .border_color(if is_top_pinned {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(entry.target.render_inspect_body(
            entry.depth + 1,
            pinned,
            snap,
            dispatch,
        ))
        .child(footer);

    if pinned {
        card = card
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
    }

    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .child(card)
        .into_any_element()
}

fn render_worker_body(alias: &str, snap: &WorkspaceSnapshot) -> AnyElement {
    let icon_name = instrument_icon_for(alias);
    let live = snap.workers.iter().find(|w| w.alias == alias);
    let mut col = div().flex().flex_col().gap(px(7.0)).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(8.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::accent())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_colored(icon_name, 15.0, theme::accent())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_primary())
                            .child(format!("@{alias}")),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .child(match live {
                                Some(w) if w.online => format!(
                                    "Online · {} active job(s) · v{}",
                                    w.active_jobs, w.version
                                ),
                                Some(w) => format!("Standby · v{}", w.version),
                                None => "Offline / historical worker".to_owned(),
                            }),
                    ),
            ),
    );

    if let Some(w) = live {
        if !w.capabilities.is_empty() {
            let mut caps = div().flex().items_center().flex_wrap().gap(px(4.0));
            for c in w.capabilities.iter().take(6) {
                caps = caps.child(chip(c.clone()));
            }
            col = col.child(caps);
        }
        if !w.active_tasks.is_empty() {
            let mut tasks = div().flex().flex_col().gap(px(3.0));
            for t in w.active_tasks.iter().take(3) {
                tasks = tasks.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_secondary())
                        .child(format!("• {} — {}", t.step, t.label)),
                );
            }
            col = col.child(tasks);
        }
    }
    col.into_any_element()
}

fn render_step_body(
    chapter_id: &str,
    ordinal: usize,
    step: &ChapterStageSubstep,
    jumps: &[ChapterStageEdge],
    next_depth: usize,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let (status_col, status_label) = step_status_style(&step.status);

    let mut header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(status_dot(status_col))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(step.step.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(badge(status_label, status_col)),
        );
    if !step.kind.is_empty() {
        header = header.child(chip(step.kind.clone()));
    }

    let mut col = div().flex().flex_col().gap(px(7.0)).child(header);

    // Counts + next direction.
    let mut meta = div().flex().items_center().flex_wrap().gap(px(6.0));
    if step.total > 0 {
        let mut s = format!("{}/{} units", step.completed, step.total);
        if step.stale > 0 {
            s.push_str(&format!(" · {} stale", step.stale));
        }
        if step.failed > 0 {
            s.push_str(&format!(" · {} failed", step.failed));
        }
        meta = meta.child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_secondary())
                .child(s),
        );
    }
    if let Some(next) = &step.next {
        meta = meta.child(
            div()
                .text_size(px(10.0))
                .text_color(theme::accent())
                .child(format!("next → {next}")),
        );
    }
    col = col.child(meta);

    if let Some(cfg_section) = step_config::render_step_config_section(&step.step, &snap.settings) {
        col = col.child(cfg_section);
    }

    // Nested inspectable worker badges.
    let mut workers: Vec<(String, bool)> = step
        .active_workers
        .iter()
        .map(|w| (w.clone(), true))
        .collect();
    if workers.is_empty() {
        if let Some(w) = &step.worker {
            workers.push((w.clone(), false));
        }
    }
    if !workers.is_empty() {
        let mut row = div().flex().items_center().flex_wrap().gap(px(4.0));
        for (alias, active) in workers {
            let tint = if active {
                theme::accent()
            } else {
                theme::text_secondary()
            };
            let target = InspectTarget::Worker {
                alias: alias.clone(),
            };
            let tid = target.inspect_id();
            let d = dispatch.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!(
                        "nested-worker-{}-{alias}-{next_depth}",
                        step.step
                    )))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(if active { tint } else { theme::border_strong() })
                    .hover(|s| s.bg(theme::bg_hover()).border_color(theme::accent()))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .on_hover(move |hovered, window, app| {
                        if *hovered {
                            d.emit(
                                AppAction::HoverInspect(Some(TooltipEntry {
                                    target: target.clone(),
                                    pos: window.mouse_position(),
                                    depth: next_depth,
                                })),
                                app,
                            );
                        } else {
                            d.emit(AppAction::ClearHoverInspect(tid.clone()), app);
                        }
                    })
                    .child(icon_colored(instrument_icon_for(&alias), 11.0, tint))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme::text_primary())
                            .child(format!("@{alias}")),
                    ),
            );
        }
        col = col.child(row);
    }

    // Nested inspectable jump edges connected to this step.
    if !jumps.is_empty() {
        let mut jrow = div().flex().items_center().flex_wrap().gap(px(4.0));
        for edge in jumps {
            let is_out = edge.from == step.step;
            let label = if is_out {
                format!(
                    "↺ {} ({} ×{})",
                    edge.to,
                    edge.scope.as_deref().unwrap_or("ch"),
                    edge.times.unwrap_or(1)
                )
            } else {
                format!("← from {}", edge.from)
            };
            let target = InspectTarget::Jump { edge: edge.clone() };
            let tid = target.inspect_id();
            let d = dispatch.clone();
            jrow = jrow.child(
                div()
                    .id(SharedString::from(format!(
                        "nested-jump-{}-{}-{next_depth}",
                        edge.from, edge.to
                    )))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(if is_out {
                        theme::status_warn()
                    } else {
                        theme::accent()
                    })
                    .hover(|s| s.bg(theme::bg_hover()))
                    .text_size(px(9.5))
                    .text_color(if is_out {
                        theme::status_warn()
                    } else {
                        theme::accent()
                    })
                    .cursor_pointer()
                    .on_hover(move |hovered, window, app| {
                        if *hovered {
                            d.emit(
                                AppAction::HoverInspect(Some(TooltipEntry {
                                    target: target.clone(),
                                    pos: window.mouse_position(),
                                    depth: next_depth,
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
        col = col.child(jrow);
    }

    // Clickable Lua functions attached to this step.
    if !step.functions.is_empty() {
        let mut fn_col = div().flex().flex_col().gap(px(3.0)).child(
            div()
                .text_size(px(9.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child("FUNCTIONS"),
        );
        let mut chips = div().flex().items_center().flex_wrap().gap(px(4.0));
        for func in &step.functions {
            chips = chips.child(render_fn_chip(
                &format!("insp-fn-{}-{}-{next_depth}", step.step, func.id),
                func,
                next_depth,
                dispatch,
            ));
        }
        fn_col = fn_col.child(chips);
        col = col.child(fn_col);
    }

    if let Some(detail) = &step.detail {
        if !detail.is_empty() {
            col = col.child(
                div()
                    .p(px(6.0))
                    .rounded(px(5.0))
                    .bg(theme::bg_surface())
                    .text_size(px(10.0))
                    .text_color(if step.status == "failed" {
                        theme::status_err()
                    } else {
                        theme::text_secondary()
                    })
                    .child(detail.clone()),
            );
        }
    }

    // "Manual…" button for model steps (copy prompt -> paste JSON answer).
    let can_manual = step.kind == "model" && step.status != "skipped" && snap.conductor_online;
    if can_manual {
        let d_manual = dispatch.clone();
        let ch_id = chapter_id.to_owned();
        let step_name = step.step.clone();
        col = col.child(
            div()
                .id(SharedString::from(format!(
                    "manual-step-{}-{next_depth}",
                    step.step
                )))
                .px(px(8.0))
                .py(px(4.5))
                .rounded(px(5.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::accent())
                .hover(|s| s.bg(theme::bg_hover()))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .cursor_pointer()
                .on_click(move |_, _, app| {
                    d_manual.emit(
                        AppAction::OpenManualStepModal {
                            chapter_id: ch_id.clone(),
                            ordinal,
                            step: step_name.clone(),
                        },
                        app,
                    );
                })
                .child(icon_colored("clipboard", 10.5, theme::accent()))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::accent())
                        .child("Manual prompt / paste…"),
                ),
        );
    }

    // "Redo from here…" button for chapter-level steps with explicit downstream impact warning.
    let can_redo = !matches!(step.step.as_str(), "crawl.discover" | "render.cast")
        && step.status != "skipped"
        && snap.conductor_online;
    if can_redo {
        let affected = downstream_chain(&step.step);
        let affects_tts = affected.contains(&"render.speak");
        let chain_preview = affected.join(" → ");
        let detail = if affects_tts {
            format!(
                "Affected steps ({}): {chain_preview}\n\nNote: includes render.speak — TTS audio takes for this chapter will be re-rendered.",
                affected.len()
            )
        } else {
            format!("Affected steps ({}): {chain_preview}", affected.len())
        };
        let spec = ConfirmModalSpec {
            title: format!("Redo Chapter #{ordinal} from {}?", step.step),
            message: format!(
                "Invalidate {} and all downstream steps for Chapter #{ordinal}, then re-run.",
                step.step
            ),
            detail: Some(detail),
            confirm_label: format!("Redo from {}", step.step),
            tone: if affects_tts { Tone::Err } else { Tone::Warn },
            action: Box::new(AppAction::RedoChapterFrom {
                chapter_id: chapter_id.to_owned(),
                ordinal,
                from_step: step.step.clone(),
            }),
        };
        let d_redo = dispatch.clone();
        col = col.child(
            div()
                .id(SharedString::from(format!(
                    "redo-from-{}-{next_depth}",
                    step.step
                )))
                .px(px(8.0))
                .py(px(4.5))
                .rounded(px(5.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(if affects_tts {
                    theme::status_err()
                } else {
                    theme::status_warn()
                })
                .hover(|s| s.bg(theme::bg_hover()))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .cursor_pointer()
                .on_click(move |_, _, app| {
                    d_redo.emit(AppAction::RequestConfirm(Box::new(spec.clone())), app);
                })
                .child(icon_colored(
                    "rotate-ccw",
                    10.5,
                    if affects_tts {
                        theme::status_err()
                    } else {
                        theme::status_warn()
                    },
                ))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if affects_tts {
                            theme::status_err()
                        } else {
                            theme::status_warn()
                        })
                        .child(format!(
                            "Redo from here… ({} step{})",
                            affected.len(),
                            if affected.len() == 1 { "" } else { "s" }
                        )),
                ),
        );
    }

    col.into_any_element()
}

/// Returns `from` and every downstream chapter step invalidated by `Op::Redo` (`ledger::redo_affects`).
fn downstream_chain(from: &str) -> Vec<&'static str> {
    if from == "digest.sound" {
        return vec!["digest.sound", "digest.assemble", "render.sound", "merge.mix"];
    }
    const CHAIN: [&str; 16] = [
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
        "render.lines",
        "render.speak",
        "render.sound",
        "merge.mix",
    ];
    match CHAIN.iter().position(|&s| s == from) {
        Some(idx) => CHAIN[idx..].to_vec(),
        None => Vec::new(),
    }
}

fn render_jump_body(edge: &ChapterStageEdge, next_depth: usize, dispatch: &Dispatch) -> AnyElement {
    let scope = edge.scope.as_deref().unwrap_or("chapter");
    let times = edge.times.unwrap_or(1);
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(badge("↺ Jump", theme::status_warn()))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text_primary())
                                .child(format!("{} → {}", edge.from, edge.to)),
                        ),
                )
                .child(chip(format!("{scope} · ×{times}"))),
        );

    if edge.declared_by.is_empty() {
        col = col.child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child("Default kernel jump edge (no custom override)."),
        );
    } else {
        let mut fn_chips = div().flex().items_center().flex_wrap().gap(px(4.0));
        for func in &edge.declared_by {
            fn_chips = fn_chips.child(render_fn_chip(
                &format!("jump-fn-{}-{}-{}", edge.from, edge.to, func.id),
                func,
                next_depth,
                dispatch,
            ));
        }
        col = col
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child("GATE / DECLARED BY"),
            )
            .child(fn_chips);
    }
    col.into_any_element()
}

fn render_function_body(func: &StepFunctionInfo, dispatch: &Dispatch) -> AnyElement {
    let title_row = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(icon_colored("code", 12.0, theme::accent()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_primary())
                .child(func.id.clone()),
        );
    let mut tags = div().flex().items_center().flex_wrap().gap(px(4.0));
    if !func.hook.is_empty() {
        tags = tags.child(badge(func.hook.clone(), theme::accent()));
    }
    if !func.package.is_empty() {
        tags = tags.child(chip(func.package.clone()));
    }
    let header = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(title_row)
        .child(tags);

    let summary_text = if func.summary.trim().is_empty() {
        "No summary declared for this Lua function.".to_owned()
    } else {
        func.summary.clone()
    };

    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(header)
        .child(
            div()
                .p(px(7.0))
                .rounded(px(6.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border())
                .text_size(px(10.5))
                .text_color(if func.summary.trim().is_empty() {
                    theme::text_muted()
                } else {
                    theme::text_secondary()
                })
                .child(summary_text),
        );

    if !func.file.is_empty() {
        let mut file_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(9.5))
                    .text_color(theme::text_muted())
                    .child(func.file.clone()),
            );
        if let Some(path) = &func.path {
            let p = path.clone();
            let d = dispatch.clone();
            file_row = file_row.child(
                div()
                    .id(SharedString::from(format!("open-fn-editor-{}", func.id)))
                    .px(px(6.0))
                    .py(px(2.5))
                    .rounded(px(4.0))
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::accent())
                    .hover(|s| s.bg(theme::bg_hover()))
                    .text_size(px(9.5))
                    .text_color(theme::accent())
                    .cursor_pointer()
                    .on_click(move |_, _, app| {
                        d.emit(AppAction::OpenFileInEditor(p.clone()), app);
                    })
                    .child("Open in editor"),
            );
        }
        col = col.child(file_row);
    }

    col.into_any_element()
}

fn render_fn_chip(
    id: &str,
    func: &StepFunctionInfo,
    next_depth: usize,
    dispatch: &Dispatch,
) -> AnyElement {
    let label = if func.hook.is_empty() {
        func.id.clone()
    } else {
        format!("{}: {}", func.hook, func.id)
    };
    let target = InspectTarget::Function(func.clone());
    let tid = target.inspect_id();
    let d_hover = dispatch.clone();

    let mut el = div()
        .id(SharedString::from(id.to_owned()))
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border_strong())
        .hover(|s| s.bg(theme::bg_hover()).border_color(theme::accent()))
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(px(9.5))
        .text_color(if func.path.is_some() {
            theme::accent()
        } else {
            theme::text_muted()
        })
        .cursor_pointer()
        .on_hover(move |hovered, window, app| {
            if *hovered {
                d_hover.emit(
                    AppAction::HoverInspect(Some(TooltipEntry {
                        target: target.clone(),
                        pos: window.mouse_position(),
                        depth: next_depth,
                    })),
                    app,
                );
            } else {
                d_hover.emit(AppAction::ClearHoverInspect(tid.clone()), app);
            }
        });

    if let Some(path) = &func.path {
        let p = path.clone();
        let d = dispatch.clone();
        el = el
            .on_click(move |_, _, app| {
                d.emit(AppAction::OpenFileInEditor(p.clone()), app);
            })
            .child(icon_colored("code", 9.5, theme::accent()));
    } else {
        el = el.child(icon_colored("code", 9.5, theme::text_muted()));
    }

    el.child(label).into_any_element()
}

pub fn step_status_style(status: &str) -> (gpui::Rgba, &'static str) {
    match status {
        "done" => (theme::status_ok(), "Done"),
        "active" => (theme::status_warn(), "Running"),
        "in_progress" => (theme::accent(), "In Progress"),
        "failed" => (theme::status_err(), "Failed"),
        "stale" => (theme::status_warn(), "Stale"),
        "skipped" => (theme::text_muted(), "Skipped"),
        _ => (theme::text_muted(), "Pending"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    fn worker_entry(alias: &str, depth: usize) -> TooltipEntry {
        TooltipEntry {
            target: InspectTarget::Worker {
                alias: alias.to_owned(),
            },
            pos: point(px(100.0), px(100.0)),
            depth,
        }
    }

    #[test]
    fn bg3_tooltip_stack_pins_nested_and_pops_one_by_one() {
        let mut stack = TooltipStack::default();
        assert!(!stack.pin_hovered());

        // Hover level 0, press T to pin.
        stack.set_hovered(Some(worker_entry("alpha", 0)));
        assert!(stack.pin_hovered());
        assert!(stack.hovered.is_none());
        assert_eq!(stack.pinned.len(), 1);

        // Hovering an already-pinned target or another depth-0 background item is ignored.
        stack.set_hovered(Some(worker_entry("alpha", 0)));
        assert!(stack.hovered.is_none());
        stack.set_hovered(Some(worker_entry("other-bg", 0)));
        assert!(stack.hovered.is_none());

        // Hover nested level 1 inside the top pinned window, press T to pin.
        stack.set_hovered(Some(worker_entry("beta", 1)));
        assert!(stack.pin_hovered());
        assert_eq!(stack.pinned.len(), 2);

        // Now even depth-1 items from the parent window are ignored until Esc pops depth-2.
        stack.set_hovered(Some(worker_entry("sibling", 1)));
        assert!(stack.hovered.is_none());

        // Esc pops one layer at a time (LIFO).
        assert!(stack.pop_pinned());
        assert_eq!(stack.pinned.len(), 1);
        assert_eq!(stack.pinned[0].target.inspect_id(), "worker:alpha");
        assert!(stack.pop_pinned());
        assert!(stack.pinned.is_empty());
        assert!(!stack.pop_pinned());
    }
}
