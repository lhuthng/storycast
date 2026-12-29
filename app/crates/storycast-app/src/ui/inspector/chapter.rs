//! Slim Chapter inspector: basic metadata, compact stage & composition summaries with detail modal triggers.

use crate::audio::PlayerSnapshot;
use crate::client::ChapterSummary;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::state::{TaskStage, WorkspaceSnapshot};
use crate::theme;
use crate::ui::widgets::{action_btn, badge, chip, panel_card, section_title, status_dot};
use gpui::{div, prelude::*, px, AnyElement};

/// Strips internal 32-hex chapter hashes and noisy `step on chapter <hash>` prefixes.
fn clean_chapter_message(raw: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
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
    player: &PlayerSnapshot,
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

    let ch_key = format!("chapter:{}", ch.id);
    let is_playing = player.active_key.as_deref() == Some(ch_key.as_str()) && player.playing;

    let mut meta_chips = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(5.0))
        .child(chip(format!("#{ord}")));
    if let Some(group) = &ch.group {
        meta_chips = meta_chips.child(chip(group.clone()));
    }
    if let Some(dur) = ch.duration {
        let mins = (dur as u64) / 60;
        let secs = (dur as u64) % 60;
        meta_chips = meta_chips.child(chip(format!("{mins}:{secs:02}")));
    }

    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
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
                                .text_size(px(14.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text_primary())
                                .child(if ch.title.is_empty() {
                                    format!("Chapter #{ord}")
                                } else {
                                    ch.title.clone()
                                }),
                        )
                        .child(badge(status_label, status_color)),
                )
                .child(meta_chips),
        );

    if ch.audio_hash.is_some() || failed {
        let mut action_row = div().flex().items_center().flex_wrap().gap(px(6.0));
        if ch.audio_hash.is_some() {
            action_row = action_row.child(action_btn(
                "insp-ch-play",
                if is_playing { "pause" } else { "play" },
                if is_playing { "Pause" } else { "Play" },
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
                action_row = action_row.child(chip("Starting…"));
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

    // Compact 4-stage summary card + button to open the full Stages & Worker Graph modal.
    let stages = [
        (TaskStage::Crawl, "Crawl", ch.crawled),
        (TaskStage::Digest, "Digest", ch.digested),
        (TaskStage::Speak, "Speak", ch.spoken),
        (TaskStage::Mix, "Mix", ch.mixed),
    ];
    let mut pill_row = div().flex().items_center().gap(px(4.0));
    for (stage_kind, name, done) in stages {
        let dot_col = if active_stage == Some(stage_kind) {
            stage_kind.color()
        } else if failure.is_some() && failed_stage == Some(stage_kind) {
            theme::status_err()
        } else if (stage_kind == TaskStage::Speak && ch.stale_takes > 0)
            || (stage_kind == TaskStage::Mix && ch.stale_audio)
        {
            theme::status_warn()
        } else if done {
            theme::status_ok()
        } else {
            theme::border_strong()
        };
        pill_row = pill_row.child(
            div()
                .flex_1()
                .px(px(6.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(if active_stage == Some(stage_kind) {
                    dot_col
                } else {
                    theme::border()
                })
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .child(status_dot(dot_col))
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_secondary())
                        .child(name),
                ),
        );
    }

    let mut stage_card = panel_card()
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title("PIPELINE STAGES"))
                .child(action_btn(
                    "insp-ch-stages-modal",
                    "layers",
                    "Details",
                    Tone::Accent,
                    dispatch,
                    AppAction::OpenChapterStagesModal {
                        chapter_id: ch.id.clone(),
                        ordinal: ord,
                    },
                )),
        )
        .child(pill_row);
    if let Some(worker) = &ch.active_worker {
        stage_card = stage_card.child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child(format!("Active worker: @{worker}")),
        );
    }
    col = col.child(stage_card);

    // Compact Composition summary card + on-demand Composition & Script modal trigger.
    let comp_summary = if ch.total_takes > 0 {
        let mut s = format!("{}/{} takes spoken", ch.spoken_takes, ch.total_takes);
        if ch.stale_takes > 0 {
            s.push_str(&format!(" · {} stale", ch.stale_takes));
        }
        if ch.failed_takes > 0 {
            s.push_str(&format!(" · {} failed", ch.failed_takes));
        }
        s
    } else if ch.digested {
        "Script ready · lines pending".to_owned()
    } else {
        "Not digested yet".to_owned()
    };

    col = col.child(
        panel_card()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("COMPOSITION"))
                    .child(action_btn(
                        "insp-ch-comp-modal",
                        "file-text",
                        "Open Script",
                        Tone::Accent,
                        dispatch,
                        AppAction::OpenChapterCompositionModal {
                            chapter_id: ch.id.clone(),
                            ordinal: ord,
                        },
                    )),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_secondary())
                    .child(comp_summary),
            ),
    );

    col.into_any_element()
}
