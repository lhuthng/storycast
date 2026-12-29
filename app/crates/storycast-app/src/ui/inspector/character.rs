//! Character inspector detail pane (shown when a character is inspected).

use crate::client::CharacterSummary;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::theme;
use crate::ui::widgets::{action_btn, badge, chip, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render(character: Option<&CharacterSummary>, dispatch: &Dispatch) -> AnyElement {
    let Some(ch) = character else {
        return div()
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child("Select a character in Cast Studio.")
            .into_any_element();
    };

    let mut aliases_row = div().flex().flex_wrap().gap(px(4.0));
    if ch.aliases.is_empty() {
        aliases_row = aliases_row.child(chip("none"));
    } else {
        for a in &ch.aliases {
            aliases_row = aliases_row.child(chip(a.clone()));
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(ch.name.clone()),
                )
                .child(if ch.pinned {
                    badge("Pinned", theme::status_ok())
                } else {
                    badge("Auto", theme::text_muted())
                }),
        )
        .child(
            panel_card()
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(section_title("VOICE & COVERAGE"))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_primary())
                        .child(
                            ch.voice
                                .clone()
                                .unwrap_or_else(|| "Unassigned voice".to_owned()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(chip(format!("{} segments", ch.segment_count)))
                        .child(chip(format!("{} chapters", ch.chapter_count))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(action_btn(
                    "insp-char-voice",
                    "volume-2",
                    "Replace Voice",
                    Tone::Accent,
                    dispatch,
                    AppAction::OpenVoiceStudioForCharacter(ch.id.clone()),
                ))
                .child(action_btn(
                    "insp-char-merge",
                    "users",
                    "Merge Into…",
                    Tone::Warn,
                    dispatch,
                    AppAction::OpenCastMergeModal(ch.id.clone()),
                )),
        )
        .child(section_title("ALIASES"))
        .child(aliases_row)
        .into_any_element()
}
