//! Chapter inspector detail pane: stage progress, failure diagnostics, playback, retry.

use crate::client::ChapterSummary;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::widgets::{action_btn, badge, panel_card, section_title, status_dot};
use bm_protocol::LogLevel;
use gpui::{div, prelude::*, px, AnyElement};

pub fn render(
    snap: &WorkspaceSnapshot,
    chapter: Option<&ChapterSummary>,
    dispatch: &Dispatch,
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
    let (status_label, status_color) = snap.chapter_status(ch);

    let stages = [
        ("Crawl", ch.crawled),
        ("Digest", ch.digested),
        ("Speak", ch.spoken),
        ("Mix", ch.mixed),
    ];
    let mut stage_col = div().flex().flex_col().gap(px(5.0));
    for (name, done) in stages {
        let col = if done {
            theme::status_ok()
        } else {
            theme::text_muted()
        };
        stage_col = stage_col.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(name),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(status_dot(col))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(col)
                                .child(if done { "Done" } else { "—" }),
                        ),
                ),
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
                        .child(format!(
                            "#{ord} · {}",
                            if ch.title.is_empty() {
                                "Untitled"
                            } else {
                                ch.title.as_str()
                            }
                        )),
                )
                .child(badge(status_label, status_color)),
        );

    if ch.audio_hash.is_some() || failure.is_some() {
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
        if failure.is_some() {
            action_row = action_row.child(action_btn(
                "insp-ch-retry",
                "refresh",
                "Retry",
                Tone::Warn,
                dispatch,
                AppAction::RetryChapter {
                    chapter_id: ch.id.clone(),
                    ordinal: ord,
                },
            ));
        }
        col = col.child(action_row);
    }

    if let Some(err) = failure {
        col = col.child(
            panel_card()
                .p(px(10.0))
                .border_color(theme::status_err())
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(badge("Error", theme::status_err()))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(err.clone()),
                ),
        );
    }

    col = col.child(section_title("STAGES")).child(stage_col);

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
        .take(8)
        .collect();
    if !ch_logs.is_empty() {
        let mut log_col = div().flex().flex_col().gap(px(4.0));
        for rec in ch_logs {
            let dot = match rec.level {
                LogLevel::Error => theme::status_err(),
                LogLevel::Warn => theme::status_warn(),
                _ => theme::accent(),
            };
            log_col = log_col.child(
                panel_card()
                    .p(px(8.0))
                    .flex()
                    .items_start()
                    .gap(px(6.0))
                    .child(div().pt(px(3.0)).child(status_dot(dot)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.0))
                            .text_color(theme::text_secondary())
                            .child(rec.message.clone()),
                    ),
            );
        }
        col = col.child(section_title("ACTIVITY")).child(log_col);
    }

    col.into_any_element()
}
