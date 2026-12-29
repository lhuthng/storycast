//! Character Merge modal: choose target character, preview impact, and confirm.

use crate::client::CharacterSummary;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::state::CastMergeModal;
use crate::theme;
use crate::ui::modal::{modal_shell, ConfirmModalSpec};
use crate::ui::widgets::{action_btn, chip, empty_state, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement, SharedString};

pub fn render_cast_merge_modal(
    modal: &CastMergeModal,
    characters: &[CharacterSummary],
    dispatch: &Dispatch,
) -> AnyElement {
    let targets: Vec<&CharacterSummary> = characters
        .iter()
        .filter(|c| c.id != modal.from_id)
        .collect();

    let mut list = div().flex().flex_col().gap(px(5.0));
    if targets.is_empty() {
        list = list.child(empty_state("users", "No other characters to merge into"));
    } else {
        for ch in targets {
            let selected = modal.selected_into.as_deref() == Some(ch.id.as_str());
            list = list.child(
                div()
                    .id(SharedString::from(format!("merge-target-{}", ch.id)))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .bg(if selected {
                        theme::bg_elevated()
                    } else {
                        theme::bg_base()
                    })
                    .border_1()
                    .border_color(if selected {
                        theme::status_warn()
                    } else {
                        theme::border()
                    })
                    .hover(|s| s.bg(theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(dispatch.on_click(AppAction::CastMergeSelectTarget(ch.id.clone())))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::text_primary())
                                    .child(ch.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme::text_muted())
                                    .child(
                                        ch.voice
                                            .clone()
                                            .unwrap_or_else(|| "Unassigned voice".to_owned()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(chip(format!("{} segs", ch.segment_count)))
                            .child(if selected {
                                icon_colored("check", 13.0, theme::status_warn()).into_any_element()
                            } else {
                                div().into_any_element()
                            }),
                    ),
            );
        }
    }

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(section_title("SELECT TARGET CHARACTER"))
        .child(list);

    if let Some(impact) = &modal.impact {
        body = body.child(
            panel_card()
                .p(px(10.0))
                .border_color(theme::status_warn())
                .text_size(px(11.0))
                .text_color(theme::status_warn())
                .child(format!(
                    "Dry-run impact: {} segment(s), {} take(s) across {} chapter(s) will be remapped & invalidated.",
                    impact.affected_segments, impact.affected_takes, impact.affected_chapters
                )),
        );
    }

    let footer = modal.selected_into.as_ref().map(|into_id| {
        let into_name = characters
            .iter()
            .find(|c| c.id == *into_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| into_id.clone());
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child(format!("{} → {into_name}", modal.from_name)),
            )
            .child(if modal.impact.is_none() {
                action_btn(
                    "merge-preview-btn",
                    "activity",
                    if modal.loading_impact {
                        "Checking…"
                    } else {
                        "Preview Impact"
                    },
                    Tone::Warn,
                    dispatch,
                    AppAction::CastMergePreviewImpact,
                )
                .into_any_element()
            } else {
                action_btn(
                    "merge-apply-btn",
                    "users",
                    "Merge Characters",
                    Tone::Err,
                    dispatch,
                    AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: "Merge characters?".to_owned(),
                        message: format!(
                            "Absorb {} into {into_name} and remap all lines?",
                            modal.from_name
                        ),
                        detail: modal.impact.as_ref().map(|i| {
                            format!(
                                "{} segment(s), {} take(s) across {} chapter(s) affected.",
                                i.affected_segments, i.affected_takes, i.affected_chapters
                            )
                        }),
                        confirm_label: "Merge".to_owned(),
                        tone: Tone::Err,
                        action: Box::new(AppAction::ApplyCharacterMerge {
                            from: modal.from_id.clone(),
                            into: into_id.clone(),
                        }),
                    })),
                )
                .into_any_element()
            })
            .into_any_element()
    });

    modal_shell(
        "cast-merge-modal",
        520.0,
        560.0,
        "users",
        Tone::Warn,
        format!("Merge {}", modal.from_name),
        Some(SharedString::from(
            "Absorb aliases and remap dialogue segments into another character.",
        )),
        body.into_any_element(),
        footer,
        dispatch,
    )
}
