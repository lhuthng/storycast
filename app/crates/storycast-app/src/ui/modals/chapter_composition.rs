//! Chapter Composition & Script modal showing narrator/character lines, voice cues, and playback.

use crate::audio::{PlaybackScope, PlayerSnapshot};
use crate::client::{ChapterComposition, ChapterSummary};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::theme;
use crate::ui::dialogue::render_dialogue_row;
use crate::ui::modal::modal_shell;
use crate::ui::widgets::{action_btn, badge, chip, empty_state, section_title};
use gpui::{div, prelude::*, px, AnyElement, SharedString};

pub fn render_chapter_composition_modal(
    chapter: &ChapterSummary,
    composition: Option<&ChapterComposition>,
    loading: bool,
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let title = if chapter.title.is_empty() {
        format!("Chapter #{} · Composition", chapter.ordinal)
    } else {
        format!("#{} {} · Composition", chapter.ordinal, chapter.title)
    };
    let subtitle = composition.map(|c| {
        let mut s = format!("{} line(s)", c.items.len());
        if c.stale_takes > 0 {
            s.push_str(&format!(" · {} stale", c.stale_takes));
        }
        if !c.cues.is_empty() {
            s.push_str(&format!(" · {} sound cue(s)", c.cues.len()));
        }
        SharedString::from(s)
    });

    let body: AnyElement = if loading && composition.is_none() {
        empty_state("file-text", "Loading chapter composition…").into_any_element()
    } else if let Some(comp) = composition {
        let mut col = div().flex().flex_col().gap(px(10.0));
        if !comp.cues.is_empty() {
            let mut cue_row = div().flex().items_center().flex_wrap().gap(px(5.0));
            for cue in &comp.cues {
                let tags = if cue.tags.is_empty() {
                    String::new()
                } else {
                    format!(": {}", cue.tags.join(", "))
                };
                cue_row = cue_row.child(chip(format!("{:.1}s · {}{}", cue.at, cue.kind, tags)));
            }
            col = col.child(section_title("SOUND CUES")).child(cue_row);
        }

        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title("SCRIPT & TAKES"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(badge("Narrator", theme::text_muted()))
                        .child(badge("Character", theme::accent())),
                ),
        );

        if comp.items.is_empty() {
            col = col.child(empty_state("file-text", "No script lines yet"));
        } else {
            let scope = PlaybackScope::ChapterSegments {
                chapter_id: comp.chapter.id.clone(),
            };
            let mut list = div().flex().flex_col().gap(px(6.0));
            for (idx, item) in comp.items.iter().enumerate() {
                list = list.child(render_dialogue_row(
                    item,
                    idx,
                    true,
                    false,
                    scope.clone(),
                    "comp-modal",
                    player,
                    dispatch,
                ));
            }
            col = col.child(list);
        }
        col.into_any_element()
    } else {
        empty_state("file-text", "Composition unavailable").into_any_element()
    };

    let footer = if chapter.audio_hash.is_some() {
        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child("Use Prev/Next in the player bar to step between segments."),
                )
                .child(action_btn(
                    "comp-modal-play-ch",
                    "play",
                    "Play Mixed Chapter",
                    Tone::Accent,
                    dispatch,
                    AppAction::PlayChapter(chapter.clone()),
                ))
                .into_any_element(),
        )
    } else {
        None
    };

    modal_shell(
        "chapter-composition-modal",
        780.0,
        660.0,
        "file-text",
        Tone::Accent,
        title,
        subtitle,
        body,
        footer,
        dispatch,
    )
}
