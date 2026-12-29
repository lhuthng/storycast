//! Grouped Voice Studio modal: pick a pack -> pick a voice -> A/B audition original vs new -> apply.

use crate::audio::PlayerSnapshot;
use crate::client::VoiceInfo;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::state::VoiceStudioModal;
use crate::theme;
use crate::ui::modal::modal_shell;
use crate::ui::widgets::{action_btn, badge, chip, empty_state, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement, SharedString};
use std::collections::BTreeMap;

pub fn render_voice_studio_modal(
    modal: &VoiceStudioModal,
    voices: &[VoiceInfo],
    auditioning: bool,
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    // Group voices cleanly by pack name.
    let mut packs: BTreeMap<String, Vec<&VoiceInfo>> = BTreeMap::new();
    for v in voices {
        let pack = if v.pack.trim().is_empty() {
            "other".to_owned()
        } else {
            v.pack.clone()
        };
        packs.entry(pack).or_default().push(v);
    }

    let active_pack = modal
        .selected_pack
        .as_deref()
        .filter(|p| packs.contains_key(*p))
        .or_else(|| packs.keys().next().map(String::as_str));

    let mut pack_col = div()
        .w(px(190.0))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(section_title("VOICE PACKS"));
    if packs.is_empty() {
        pack_col = pack_col.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No voice packs loaded."),
        );
    } else {
        for (pack_name, list) in &packs {
            let active = active_pack == Some(pack_name.as_str());
            pack_col = pack_col.child(
                div()
                    .id(SharedString::from(format!("vs-pack-{pack_name}")))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(if active {
                        theme::bg_elevated()
                    } else {
                        theme::bg_base()
                    })
                    .border_1()
                    .border_color(if active {
                        theme::accent()
                    } else {
                        theme::border()
                    })
                    .hover(|s| s.bg(theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(
                        dispatch.on_click(AppAction::VoiceStudioSelectPack(pack_name.clone())),
                    )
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
                            .text_size(px(11.0))
                            .font_weight(if active {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(theme::text_primary())
                            .child(pack_name.clone()),
                    )
                    .child(chip(list.len().to_string())),
            );
        }
    }

    let mut voices_col = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_title(
            active_pack
                .map(|p| format!("VOICES IN {}", p.to_uppercase()))
                .unwrap_or_else(|| "VOICES".to_owned()),
        ));

    if let Some(pack) = active_pack {
        if let Some(list) = packs.get(pack) {
            let mut rows = div().flex().flex_col().gap(px(5.0));
            for v in list {
                let selected = modal.selected_voice.as_deref() == Some(v.id.as_str());
                let is_current = modal.current_voice.as_deref() == Some(v.id.as_str());
                let mut meta = div().flex().items_center().flex_wrap().gap(px(4.0));
                for lang in v.languages.iter().take(3) {
                    meta = meta.child(chip(lang.clone()));
                }
                for tag in v.tags.iter().take(4) {
                    meta = meta.child(
                        div()
                            .text_size(px(9.0))
                            .text_color(theme::text_muted())
                            .child(tag.clone()),
                    );
                }
                rows = rows.child(
                    div()
                        .id(SharedString::from(format!("vs-voice-{}", v.id)))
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
                            theme::accent()
                        } else {
                            theme::border()
                        })
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(
                            dispatch.on_click(AppAction::VoiceStudioSelectVoice(v.id.clone())),
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(theme::text_primary())
                                                .child(
                                                    v.name
                                                        .as_deref()
                                                        .filter(|s| !s.is_empty())
                                                        .unwrap_or(&v.id)
                                                        .to_owned(),
                                                ),
                                        )
                                        .child(if is_current {
                                            badge("Current", theme::status_ok()).into_any_element()
                                        } else {
                                            div().into_any_element()
                                        }),
                                )
                                .child(meta),
                        )
                        .child(if selected {
                            icon_colored("check", 14.0, theme::accent()).into_any_element()
                        } else {
                            div().into_any_element()
                        }),
                );
            }
            voices_col = voices_col.child(rows);
        }
    } else {
        voices_col = voices_col.child(empty_state("volume-2", "No voices available"));
    }

    // A/B Audition comparison strip (Original vs Try Selected Voice).
    let mut audition_card = panel_card()
        .p(px(12.0))
        .bg(theme::bg_elevated())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section_title("AUDITION & COMPARE"));

    if let Some(seg) = &modal.sample_segment {
        let orig_playing = player.active_key.as_deref()
            == Some(format!("seg:{}:{}", seg.chapter_id, seg.line_id).as_str())
            && player.playing;
        audition_card = audition_card
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_secondary())
                    .child(format!("“{}”", seg.text)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(action_btn(
                        "vs-listen-orig",
                        if orig_playing { "pause" } else { "play" },
                        if orig_playing {
                            "Pause Original"
                        } else {
                            "Listen Original"
                        },
                        Tone::Neutral,
                        dispatch,
                        AppAction::VoiceStudioPlayOriginal,
                    ))
                    .child(if let Some(sel) = &modal.selected_voice {
                        action_btn(
                            "vs-try-voice",
                            "sparkles",
                            if auditioning {
                                "Synthesizing…".to_owned()
                            } else {
                                format!("Try {sel}")
                            },
                            Tone::Accent,
                            dispatch,
                            AppAction::VoiceStudioTrySelected,
                        )
                        .into_any_element()
                    } else {
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_muted())
                            .child("Select a voice above to audition.")
                            .into_any_element()
                    }),
            );
    } else {
        audition_card = audition_card.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No sample segment available for this character yet."),
        );
    }

    if let Some(impact) = &modal.impact {
        audition_card = audition_card.child(
            div()
                .p(px(8.0))
                .rounded(px(6.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::status_warn())
                .text_size(px(11.0))
                .text_color(theme::status_warn())
                .child(format!(
                    "Impact: {} segment(s), {} take(s) across {} chapter(s) will be re-rendered.",
                    impact.affected_segments, impact.affected_takes, impact.affected_chapters
                )),
        );
    }

    let body = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(14.0))
                .child(pack_col)
                .child(voices_col),
        )
        .child(audition_card);

    let footer = if let (Some(cid), Some(voice)) = (&modal.character_id, &modal.selected_voice) {
        let mut row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child(format!("Assigning {voice} to {}", modal.character_name)),
            );
        let mut btns = div().flex().items_center().gap(px(8.0));
        if modal.impact.is_none() {
            btns = btns.child(action_btn(
                "vs-preview-impact",
                "activity",
                if modal.loading_impact {
                    "Checking…"
                } else {
                    "Preview Impact"
                },
                Tone::Warn,
                dispatch,
                AppAction::VoiceStudioPreviewImpact,
            ));
        } else {
            btns = btns.child(action_btn(
                "vs-apply-voice",
                "check",
                "Apply Voice Change",
                Tone::Ok,
                dispatch,
                AppAction::RequestConfirm(Box::new(crate::ui::modal::ConfirmModalSpec {
                    title: "Replace character voice?".to_owned(),
                    message: format!(
                        "Switch {} to voice {}?",
                        modal.character_name, voice
                    ),
                    detail: modal.impact.as_ref().map(|i| {
                        format!(
                            "{} segment(s), {} take(s) across {} chapter(s) will be invalidated.",
                            i.affected_segments, i.affected_takes, i.affected_chapters
                        )
                    }),
                    confirm_label: "Replace Voice".to_owned(),
                    tone: Tone::Warn,
                    action: Box::new(AppAction::ApplyVoiceReplace {
                        character_id: cid.clone(),
                        voice: voice.clone(),
                    }),
                })),
            ));
        }
        row = row.child(btns);
        Some(row.into_any_element())
    } else {
        None
    };

    let subtitle = Some(SharedString::from(format!(
        "Current: {}",
        modal.current_voice.as_deref().unwrap_or("unassigned")
    )));

    modal_shell(
        "voice-studio-modal",
        740.0,
        640.0,
        "volume-2",
        Tone::Accent,
        format!("Voice Studio · {}", modal.character_name),
        subtitle,
        body.into_any_element(),
        footer,
        dispatch,
    )
}
