//! Chapter inspector detail pane: stage progress, clean diagnostics, playback, retry.

use crate::client::ChapterSummary;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::state::{TaskStage, WorkspaceSnapshot};
use crate::theme;
use crate::ui::dialogue::{auditioning_line, render_dialogue_row};
use crate::ui::widgets::{action_btn, badge, section_title, status_dot};
use bm_protocol::LogLevel;
use gpui::{div, prelude::*, px, AnyElement};

/// Strips internal 32-hex chapter hashes and noisy `step on chapter <hash>` prefixes.
fn clean_chapter_message(raw: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    let mut skip_next_chapter_word = false;
    for tok in raw.split_whitespace() {
        let stripped = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let is_hex32 = stripped.len() == 32 && stripped.chars().all(|c| c.is_ascii_hexdigit());
        if is_hex32 {
            if words.last().is_some_and(|w| w.eq_ignore_ascii_case("chapter")) {
                words.pop();
            }
            if words.last().is_some_and(|w| w.eq_ignore_ascii_case("on")) {
                words.pop();
            }
            continue;
        }
        if skip_next_chapter_word {
            skip_next_chapter_word = false;
            continue;
        }
        words.push(tok);
    }
    words.join(" ").trim().to_owned()
}

fn friendly_stage_name(step: Option<&str>) -> &'static str {
    match step.and_then(TaskStage::from_step) {
        Some(TaskStage::Crawl) => "Crawl",
        Some(TaskStage::Digest) => "Digest",
        Some(TaskStage::Speak) => "Speak",
        Some(TaskStage::Mix) => "Mix",
        None => "Pipeline",
    }
}

pub fn render(
    snap: &WorkspaceSnapshot,
    chapter: Option<&ChapterSummary>,
    dispatch: &Dispatch,
    starting_conductor: bool,
) -> AnyElement {
    let Some(ch) = chapter else {
        return div()
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child("Select a chapter.")
            .into_any_element();
    };
    let ord = ch.ordinal;
    let failure = snap.chapter_failures.get(&ord);
    let failed = snap.chapter_is_failed(ch);
    let active_stage = snap.chapter_active_stage.get(&ord).copied();
    let failed_stage = ch.failed_step.as_deref().and_then(TaskStage::from_step);
    let (status_label, status_color) = snap.chapter_status(ch);

    let stages = [
        (TaskStage::Crawl, "Crawl", ch.crawled),
        (TaskStage::Digest, "Digest", ch.digested),
        (TaskStage::Speak, "Speak", ch.spoken),
        (TaskStage::Mix, "Mix", ch.mixed),
    ];
    let mut stage_col = div().flex().flex_col().gap(px(4.0));
    for (stage_kind, name, done) in stages {
        let (label, col) = if active_stage == Some(stage_kind) {
            let label = if stage_kind == TaskStage::Speak && ch.total_takes > 0 {
                format!("{} {}/{}", stage_kind.active_label(), ch.spoken_takes, ch.total_takes)
            } else {
                stage_kind.active_label().to_owned()
            };
            (label, theme::status_warn())
        } else if failure.is_some() && failed_stage == Some(stage_kind) {
            ("Failed".to_owned(), theme::status_err())
        } else if stage_kind == TaskStage::Mix && ch.failed_takes > 0 && ch.mixed {
            ("Incomplete".to_owned(), theme::status_warn())
        } else if (stage_kind == TaskStage::Speak && ch.stale_takes > 0)
            || (stage_kind == TaskStage::Mix && ch.stale_audio)
        {
            ("Stale".to_owned(), theme::status_warn())
        } else if done {
            ("Done".to_owned(), theme::status_ok())
        } else {
            ("—".to_owned(), theme::text_muted())
        };
        let mut right = div().flex().items_center().gap(px(5.0));
        if stage_kind == TaskStage::Speak && ch.total_takes > 0 {
            let mut progress = format!("{}/{} takes", ch.spoken_takes, ch.total_takes);
            if ch.stale_takes > 0 {
                progress.push_str(&format!(" · {} stale", ch.stale_takes));
            }
            if ch.failed_takes > 0 {
                progress.push_str(&format!(" · {} failed", ch.failed_takes));
            }
            right = right.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme::text_muted())
                    .child(progress),
            );
        }
        right = right
            .child(status_dot(col))
            .child(div().text_size(px(10.0)).text_color(col).child(label));
        stage_col = stage_col.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(name),
                )
                .child(right),
        );
    }

    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(if ch.title.is_empty() {
                            format!("Chapter #{ord}")
                        } else {
                            ch.title.clone()
                        }),
                )
                .child(badge(status_label, status_color)),
        );

    if ch.audio_hash.is_some() || failed {
        let mut action_row = div().flex().items_center().gap(px(6.0));
        if ch.audio_hash.is_some() {
            action_row = action_row.child(action_btn(
                "insp-ch-play",
                "play",
                "Play",
                Tone::Accent,
                dispatch,
                AppAction::PlayChapter(ch.clone()),
            ));
        }
        if failed {
            let retrying = snap.retrying_chapters.contains(&ord);
            let starting = snap.conductor_connecting || starting_conductor;
            if retrying {
                action_row = action_row.child(badge("Retrying…", theme::status_warn()));
            } else if starting {
                action_row = action_row.child(
                    div()
                        .px(px(9.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border())
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child("Starting…"),
                );
            } else {
                let label = if snap.run_state == "idle" {
                    "Retry & Start"
                } else {
                    "Retry"
                };
                action_row = action_row.child(action_btn(
                    "insp-ch-retry",
                    "refresh",
                    label,
                    Tone::Warn,
                    dispatch,
                    AppAction::RetryChapter {
                        chapter_id: ch.id.clone(),
                        ordinal: ord,
                    },
                ));
            }
        }
        col = col.child(action_row);
        if let Some(retry_err) = snap.chapter_retry_errors.get(&ord) {
            col = col.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme::status_err())
                    .child(retry_err.clone()),
            );
        }
    }

    if let Some(err) = failure {
        let stage_name = friendly_stage_name(ch.failed_step.as_deref());
        let raw_reason = ch.failed_reason.as_deref().unwrap_or(err.as_str());
        let clean = clean_chapter_message(raw_reason);
        col = col.child(
            div()
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(gpui::rgb(0x241416))
                .border_1()
                .border_color(gpui::rgb(0x5c262a))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::status_err())
                        .child(format!("{stage_name} failed")),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(clean),
                ),
        );
    }

    col = col.child(section_title("STAGES")).child(stage_col);

    if let Some(composition) = snap
        .chapter_composition
        .as_ref()
        .filter(|composition| composition.chapter.id == ch.id)
    {
        let summary = if composition.chapter.stale_audio || composition.stale_takes > 0 {
            format!(
                "{} takes · {} stale{}",
                composition.total_takes,
                composition.stale_takes,
                if composition.chapter.stale_audio {
                    " · mix stale"
                } else {
                    ""
                }
            )
        } else {
            format!("{} takes", composition.total_takes)
        };
        let summary_color = if composition.chapter.stale_audio || composition.stale_takes > 0 {
            theme::status_warn()
        } else {
            theme::text_muted()
        };
        let mut list = div().flex().flex_col().gap(px(6.0));
        for item in &composition.items {
            let auditioning = auditioning_line(snap, item);
            list = list.child(render_dialogue_row(
                item,
                true,
                None,
                auditioning,
                "chapter",
                dispatch,
            ));
        }
        col = col
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(section_title("COMPOSITION"))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(summary_color)
                            .child(summary),
                    ),
            )
            .child(list);
    }

    let ch_logs: Vec<_> = snap
        .logs
        .iter()
        .rev()
        .filter(|l| {
            l.chapter
                .as_ref()
                .and_then(|c| c.ordinal)
                .is_some_and(|o| o as usize == ord)
        })
        .take(6)
        .collect();
    if !ch_logs.is_empty() {
        let mut log_col = div().flex().flex_col().gap(px(2.0));
        for rec in ch_logs {
            let dot = match rec.level {
                LogLevel::Error => theme::status_err(),
                LogLevel::Warn => theme::status_warn(),
                _ => theme::status_ok(),
            };
            let stage_name = friendly_stage_name(rec.step.as_deref());
            let who = rec
                .worker_alias
                .as_deref()
                .map(|a| format!("@{a}"))
                .unwrap_or_else(|| "conductor".to_owned());
            let detail = rec
                .message
                .rsplit_once('(')
                .and_then(|(_, rest)| rest.strip_suffix(')'))
                .map(|dur| format!("{stage_name} · {dur}"))
                .unwrap_or_else(|| {
                    if rec.level == LogLevel::Error {
                        format!("{stage_name} failed")
                    } else {
                        stage_name.to_owned()
                    }
                });
            log_col = log_col.child(
                div()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(status_dot(dot))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme::text_primary())
                                    .child(detail),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .child(who),
                    ),
            );
        }
        col = col.child(section_title("RECENT")).child(log_col);
    }

    col.into_any_element()
}
