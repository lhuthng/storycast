//! Full 18-step directed pipeline graph modal with jump edges, clickable script functions, and floating worker hover popovers.

use crate::client::{
    ChapterStageDetail, ChapterStageEdge, ChapterStageSubstep, ChapterStages, ChapterSummary,
    StepFunctionInfo,
};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::state::{TaskStage, WorkspaceSnapshot};
use crate::theme;
use crate::ui::fleet::instrument_icon_for;
use crate::ui::modal::modal_shell;
use crate::ui::widgets::{badge, chip, panel_card, section_title, status_dot};
use gpui::{deferred, div, prelude::*, px, AnyElement, SharedString};

pub fn render_chapter_stages_modal(
    chapter: &ChapterSummary,
    stages: Option<&ChapterStages>,
    loading: bool,
    hovered_worker: Option<&str>,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let title = if chapter.title.is_empty() {
        format!("Chapter #{} · Pipeline Graph", chapter.ordinal)
    } else {
        format!("#{} {} · Pipeline Graph", chapter.ordinal, chapter.title)
    };
    let subtitle = chapter
        .group
        .as_ref()
        .map(|g| SharedString::from(format!("{g} · All 18 steps, jumps & attached functions")));

    let fallback_stages = build_fallback_stages(chapter, snap);
    let list: &[ChapterStageDetail] = stages
        .map(|s| s.stages.as_slice())
        .unwrap_or(&fallback_stages);
    let edges: &[ChapterStageEdge] = stages.map(|s| s.edges.as_slice()).unwrap_or(&[]);
    let jumps: Vec<&ChapterStageEdge> = edges.iter().filter(|e| e.kind == "jump").collect();

    let mut body = div().flex().flex_col().gap(px(14.0)).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_title("ALL PIPELINE STEPS (DIRECTED GRAPH)"))
            .child(if loading {
                badge("Refreshing…", theme::status_warn()).into_any_element()
            } else {
                div()
                    .text_size(px(10.0))
                    .text_color(theme::text_muted())
                    .child("Hover a worker badge for details · Click a function to open in editor")
                    .into_any_element()
            }),
    );

    // Stage lanes showing every internal step in exact directed order.
    let mut lanes = div().flex().flex_col().gap(px(10.0));
    for (stage_idx, st) in list.iter().enumerate() {
        if stage_idx > 0 {
            lanes = lanes.child(
                div()
                    .pl(px(18.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon_colored("chevron-down", 12.0, stage_color(&st.stage)))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child(format!("next → {}", stage_label(&st.stage))),
                    ),
            );
        }
        lanes = lanes.child(render_stage_lane(st, &jumps, hovered_worker, snap, dispatch));
    }
    body = body.child(lanes);

    // Explicit directed jump table with scope, repeat limit, and declaring/gate functions.
    if !jumps.is_empty() {
        let mut jump_rows = div().flex().flex_col().gap(px(6.0));
        for jump in &jumps {
            jump_rows = jump_rows.child(render_jump_row(jump, dispatch));
        }
        body = body
            .child(section_title("JUMP EDGES & GATE FUNCTIONS"))
            .child(
                panel_card()
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(jump_rows),
            );
    }

    modal_shell(
        "chapter-stages-modal",
        900.0,
        720.0,
        "layers",
        Tone::Accent,
        title,
        subtitle,
        body.into_any_element(),
        None,
        dispatch,
    )
}

fn render_stage_lane(
    st: &ChapterStageDetail,
    jumps: &[&ChapterStageEdge],
    hovered_worker: Option<&str>,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let (status_col, status_label) = status_style(&st.status);
    let accent = stage_color(&st.stage);

    let mut header_right = div().flex().items_center().gap(px(6.0));
    if st.total > 0 {
        let mut p = format!("{}/{}", st.completed, st.total);
        if st.stale > 0 {
            p.push_str(&format!(" · {} stale", st.stale));
        }
        if st.failed > 0 {
            p.push_str(&format!(" · {} err", st.failed));
        }
        header_right = header_right.child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child(p),
        );
    }
    header_right = header_right.child(badge(status_label, status_col));

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(status_dot(accent))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(stage_label(&st.stage)),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(format!("{} steps", st.substeps.len())),
                ),
        )
        .child(header_right);

    let mut steps_flow = div().flex().items_start().flex_wrap().gap(px(6.0));
    if st.substeps.is_empty() {
        steps_flow = steps_flow.child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child("Loading step graph…"),
        );
    } else {
        for sub in &st.substeps {
            steps_flow = steps_flow.child(render_step_card(
                sub,
                accent,
                jumps,
                hovered_worker,
                snap,
                dispatch,
            ));
        }
    }

    panel_card()
        .p(px(10.0))
        .border_color(if st.status == "active" {
            accent
        } else if st.status == "failed" {
            theme::status_err()
        } else {
            theme::border()
        })
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(header)
        .child(steps_flow)
        .into_any_element()
}

fn render_step_card(
    sub: &ChapterStageSubstep,
    accent: gpui::Rgba,
    jumps: &[&ChapterStageEdge],
    hovered_worker: Option<&str>,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let (status_col, status_label) = status_style(&sub.status);
    let short_name = sub
        .step
        .split_once('.')
        .map(|(_, s)| s)
        .unwrap_or(&sub.step);

    let outgoing_jumps: Vec<&ChapterStageEdge> =
        jumps.iter().copied().filter(|j| j.from == sub.step).collect();
    let incoming_jumps: Vec<&ChapterStageEdge> =
        jumps.iter().copied().filter(|j| j.to == sub.step).collect();

    let mut top = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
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
                        .child(short_name.to_owned()),
                ),
        )
        .child(badge(status_label, status_col));

    if !sub.kind.is_empty() {
        top = top.child(chip(sub.kind.clone()));
    }

    let mut meta = div().flex().items_center().flex_wrap().gap(px(4.0));
    if sub.total > 0 {
        let mut s = format!("{}/{}", sub.completed, sub.total);
        if sub.stale > 0 {
            s.push_str(&format!(" · {} stale", sub.stale));
        }
        if sub.failed > 0 {
            s.push_str(&format!(" · {} err", sub.failed));
        }
        meta = meta.child(
            div()
                .text_size(px(9.5))
                .text_color(theme::text_muted())
                .child(s),
        );
    }
    if let Some(next) = &sub.next {
        let next_short = next.split_once('.').map(|(_, s)| s).unwrap_or(next);
        meta = meta.child(
            div()
                .text_size(px(9.5))
                .text_color(accent)
                .child(format!("→ {next_short}")),
        );
    } else {
        meta = meta.child(
            div()
                .text_size(px(9.5))
                .text_color(theme::text_muted())
                .child(if sub.step == "merge.mix" {
                    "end"
                } else {
                    "standalone"
                }),
        );
    }

    // Worker badges with floating hover popover (zero layout shift).
    let mut workers_row = div().flex().items_center().flex_wrap().gap(px(4.0));
    if !sub.active_workers.is_empty() {
        for alias in &sub.active_workers {
            let hover_key = format!("{}:{alias}", sub.step);
            workers_row = workers_row.child(worker_logo_pill(
                &hover_key,
                alias,
                true,
                hovered_worker == Some(hover_key.as_str()),
                accent,
                snap,
                dispatch,
            ));
        }
    } else if let Some(w) = &sub.worker {
        let hover_key = format!("{}:{w}", sub.step);
        workers_row = workers_row.child(worker_logo_pill(
            &hover_key,
            w,
            false,
            hovered_worker == Some(hover_key.as_str()),
            theme::text_secondary(),
            snap,
            dispatch,
        ));
    }

    let mut card = div()
        .w(px(206.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(if sub.status == "active" {
            accent
        } else if sub.status == "failed" {
            theme::status_err()
        } else if sub.status == "done" {
            theme::status_ok()
        } else {
            theme::border()
        })
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(top)
        .child(meta);

    if !sub.active_workers.is_empty() || sub.worker.is_some() {
        card = card.child(workers_row);
    }

    // Jump direction badges directly on the step card.
    if !outgoing_jumps.is_empty() || !incoming_jumps.is_empty() {
        let mut jump_row = div().flex().items_center().flex_wrap().gap(px(4.0));
        for j in outgoing_jumps {
            let to_short = j.to.split_once('.').map(|(_, s)| s).unwrap_or(&j.to);
            let scope = j.scope.as_deref().unwrap_or("jump");
            let times = j.times.map(|t| format!("×{t}")).unwrap_or_default();
            jump_row = jump_row.child(badge(
                format!("↺ {to_short} ({scope} {times})"),
                theme::status_warn(),
            ));
        }
        for j in incoming_jumps {
            let from_short = j.from.split_once('.').map(|(_, s)| s).unwrap_or(&j.from);
            jump_row = jump_row.child(badge(format!("← {from_short}"), theme::accent()));
        }
        card = card.child(jump_row);
    }

    // Attached Lua functions (clickable to open in configured editor).
    if !sub.functions.is_empty() {
        let mut fn_row = div().flex().items_center().flex_wrap().gap(px(3.0));
        for func in &sub.functions {
            fn_row = fn_row.child(render_function_chip(
                &format!("step-{}-fn-{}", sub.step, func.id),
                func,
                dispatch,
            ));
        }
        card = card.child(fn_row);
    }

    if let Some(detail) = &sub.detail {
        if !detail.is_empty() {
            card = card.child(
                div()
                    .text_size(px(9.5))
                    .text_color(if sub.status == "failed" {
                        theme::status_err()
                    } else {
                        theme::text_muted()
                    })
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(detail.clone()),
            );
        }
    }

    card.into_any_element()
}

fn render_jump_row(jump: &ChapterStageEdge, dispatch: &Dispatch) -> AnyElement {
    let scope = jump.scope.as_deref().unwrap_or("chapter");
    let times = jump
        .times
        .map(|t| format!("max {t}×"))
        .unwrap_or_default();
    let mut right = div().flex().items_center().flex_wrap().gap(px(4.0));
    if jump.declared_by.is_empty() {
        right = right.child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child("default kernel edge"),
        );
    } else {
        for func in &jump.declared_by {
            right = right.child(render_function_chip(
                &format!("jump-{}-{}-{}", jump.from, jump.to, func.id),
                func,
                dispatch,
            ));
        }
    }

    div()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(badge("↺", theme::status_warn()))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text_primary())
                        .child(format!("{}  ──▶  {}", jump.from, jump.to)),
                )
                .child(chip(format!("{scope} · {times}"))),
        )
        .child(right)
        .into_any_element()
}

fn render_function_chip(
    id: &str,
    func: &StepFunctionInfo,
    dispatch: &Dispatch,
) -> AnyElement {
    let label = if func.hook.is_empty() {
        func.id.clone()
    } else {
        format!("{}: {}", func.hook, func.id)
    };
    let mut el = div()
        .id(SharedString::from(id.to_owned()))
        .px(px(5.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border_strong())
        .flex()
        .items_center()
        .gap(px(3.0))
        .text_size(px(9.5))
        .text_color(if func.path.is_some() {
            theme::accent()
        } else {
            theme::text_muted()
        });

    if let Some(path) = &func.path {
        let p = path.clone();
        let d = dispatch.clone();
        el = el
            .cursor_pointer()
            .hover(|s| s.bg(theme::bg_hover()).border_color(theme::accent()))
            .on_click(move |_, _, app| {
                d.emit(AppAction::OpenFileInEditor(p.clone()), app);
            })
            .child(icon_colored("code", 9.0, theme::accent()));
    } else {
        el = el.child(icon_colored("code", 9.0, theme::text_muted()));
    }

    el.child(label).into_any_element()
}

fn worker_logo_pill(
    hover_key: &str,
    alias: &str,
    active: bool,
    hovered: bool,
    tint: gpui::Rgba,
    snap: &WorkspaceSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let icon_name = instrument_icon_for(alias);
    let key_owned = hover_key.to_owned();
    let d_hover = dispatch.clone();

    let mut wrapper = div()
        .relative()
        .id(SharedString::from(format!("stage-worker-{hover_key}")))
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .bg(if hovered {
            theme::bg_hover()
        } else {
            theme::bg_surface()
        })
        .border_1()
        .border_color(if active || hovered {
            tint
        } else {
            theme::border_strong()
        })
        .flex()
        .items_center()
        .gap(px(4.0))
        .cursor_pointer()
        .on_hover(move |is_hovered, _, app| {
            d_hover.emit(
                AppAction::HoverStageWorker(if *is_hovered {
                    Some(key_owned.clone())
                } else {
                    None
                }),
                app,
            );
        })
        .child(icon_colored(icon_name, 12.0, tint))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_primary())
                .child(format!("@{alias}")),
        );

    // Render floating popover below the badge without shifting layout.
    if hovered {
        let popover = div()
            .absolute()
            .top(px(24.0))
            .left_0()
            .w(px(250.0))
            .child(render_worker_popover(alias, snap));
        wrapper = wrapper.child(deferred(popover));
    }

    wrapper.into_any_element()
}

fn render_worker_popover(alias: &str, snap: &WorkspaceSnapshot) -> AnyElement {
    let icon_name = instrument_icon_for(alias);
    let live = snap.workers.iter().find(|w| w.alias == alias);
    let mut card = panel_card()
        .p(px(10.0))
        .bg(theme::bg_elevated())
        .border_color(theme::accent())
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(6.0));

    let head = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(7.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::accent())
                .flex()
                .items_center()
                .justify_center()
                .child(icon_colored(icon_name, 14.0, theme::accent())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(11.5))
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
                                "Online · {} job(s) · v{}",
                                w.active_jobs, w.version
                            ),
                            Some(w) => format!("Standby · v{}", w.version),
                            None => "Offline / historical worker".to_owned(),
                        }),
                ),
        );

    card = card.child(head);
    if let Some(w) = live {
        if !w.capabilities.is_empty() {
            let mut caps = div().flex().items_center().flex_wrap().gap(px(4.0));
            for c in w.capabilities.iter().take(4) {
                caps = caps.child(chip(c.clone()));
            }
            card = card.child(caps);
        }
    }
    card.into_any_element()
}

fn stage_label(stage: &str) -> String {
    match stage {
        "crawl" => "Crawl".to_owned(),
        "digest" => "Digest".to_owned(),
        "speak" | "render" => "Render".to_owned(),
        "mix" | "merge" => "Merge".to_owned(),
        other => other.to_owned(),
    }
}

fn stage_color(stage: &str) -> gpui::Rgba {
    match stage {
        "crawl" => TaskStage::Crawl.color(),
        "digest" => TaskStage::Digest.color(),
        "speak" | "render" => TaskStage::Speak.color(),
        "mix" | "merge" => TaskStage::Mix.color(),
        _ => theme::accent(),
    }
}

fn status_style(status: &str) -> (gpui::Rgba, &'static str) {
    match status {
        "done" => (theme::status_ok(), "Done"),
        "active" => (theme::status_warn(), "Running"),
        "in_progress" => (theme::accent(), "In Progress"),
        "failed" => (theme::status_err(), "Failed"),
        "stale" => (theme::status_warn(), "Stale"),
        _ => (theme::text_muted(), "Pending"),
    }
}

/// Immediate local fallback while `GET /chapters/{id}/stages` is loading.
fn build_fallback_stages(ch: &ChapterSummary, snap: &WorkspaceSnapshot) -> Vec<ChapterStageDetail> {
    let active = snap.chapter_active_stage.get(&ch.ordinal).copied();
    let failed_stage = ch.failed_step.as_deref().and_then(TaskStage::from_step);
    let make = |stage: TaskStage, name: &str, done: bool, completed: usize, total: usize| {
        let status = if active == Some(stage) {
            "active"
        } else if failed_stage == Some(stage) && snap.chapter_is_failed(ch) {
            "failed"
        } else if (stage == TaskStage::Speak && ch.stale_takes > 0)
            || (stage == TaskStage::Mix && ch.stale_audio)
        {
            "stale"
        } else if done {
            "done"
        } else {
            "pending"
        };
        let last_worker = snap
            .logs
            .iter()
            .rev()
            .find(|l| {
                l.chapter
                    .as_ref()
                    .and_then(|c| c.ordinal)
                    .is_some_and(|o| o as usize == ch.ordinal)
                    && l.step
                        .as_deref()
                        .and_then(TaskStage::from_step)
                        == Some(stage)
                    && l.worker_alias.is_some()
            })
            .and_then(|l| l.worker_alias.clone());
        let active_workers = if active == Some(stage) {
            ch.active_worker
                .clone()
                .or_else(|| last_worker.clone())
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        ChapterStageDetail {
            stage: name.to_owned(),
            status: status.to_owned(),
            active_workers,
            last_worker,
            completed,
            total,
            failed: if stage == TaskStage::Speak {
                ch.failed_takes
            } else {
                0
            },
            stale: if stage == TaskStage::Speak {
                ch.stale_takes
            } else {
                0
            },
            substeps: Vec::new(),
        }
    };
    vec![
        make(TaskStage::Crawl, "crawl", ch.crawled, 0, 0),
        make(TaskStage::Digest, "digest", ch.digested, 0, 0),
        make(
            TaskStage::Speak,
            "render",
            ch.spoken,
            ch.spoken_takes,
            ch.total_takes,
        ),
        make(TaskStage::Mix, "merge", ch.mixed, 0, 0),
    ]
}
