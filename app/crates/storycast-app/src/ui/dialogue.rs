//! Shared dialogue segment row used by Cast Studio and the chapter composition.

use crate::client::SegmentItem;
use crate::dispatch::{AppAction, Dispatch};
use crate::icons::icon_colored;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::widgets::{badge, chip, panel_card};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_dialogue_row(
    seg: &SegmentItem,
    show_speaker: bool,
    audition_voice: Option<&str>,
    auditioning: bool,
    scope: &str,
    dispatch: &Dispatch,
) -> AnyElement {
    let line_num = seg.line_id.rsplit(':').next().unwrap_or(&seg.line_id);
    let label = if seg.chapter_title.is_empty() {
        format!("#{} · Line {line_num}", seg.chapter_ordinal)
    } else {
        format!("#{} {} · Line {line_num}", seg.chapter_ordinal, seg.chapter_title)
    };
    let has_audio = seg.audio_hash.is_some();
    let mut meta = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(chip(label));
    if show_speaker && !seg.speaker_name.is_empty() {
        meta = meta.child(chip(seg.speaker_name.clone()));
    }
    if show_speaker {
        if let Some(voice) = &seg.voice {
            meta = meta.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme::text_muted())
                    .child(voice.clone()),
            );
        }
    }
    if seg.stale {
        meta = meta.child(badge("stale", theme::status_warn()));
    }
    meta = meta.child(
        div()
            .text_size(px(10.0))
            .text_color(theme::text_muted())
            .child(
                seg.duration
                    .map(|d| format!("{d:.1}s"))
                    .unwrap_or_else(|| "—".to_owned()),
            ),
    );

    let mut right = div().flex().items_center().gap(px(6.0));
    if let Some(voice) = audition_voice {
        let voice = voice.to_owned();
        let chapter_id = seg.chapter_id.clone();
        let line_id = seg.line_id.clone();
        let text = seg.text.clone();
        let d_try = dispatch.clone();
        let id = gpui::SharedString::from(format!(
            "{scope}-try-{}-{}",
            seg.chapter_id, seg.line_id
        ));
        right = right.child(
            div()
                .id(id)
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border_strong())
                .hover(|s| s.bg(theme::bg_hover()).border_color(theme::accent()))
                .text_size(px(10.0))
                .text_color(theme::text_primary())
                .cursor_pointer()
                .on_click(move |_, _, app| {
                    d_try.emit(
                        AppAction::AuditionSegment {
                            voice: voice.clone(),
                            chapter_id: chapter_id.clone(),
                            line_id: line_id.clone(),
                            text: text.clone(),
                        },
                        app,
                    )
                })
                .child(if auditioning { "Trying…" } else { "Try" }),
        );
    }
    let play_id = gpui::SharedString::from(format!(
        "{scope}-play-{}-{}",
        seg.chapter_id, seg.line_id
    ));
    right = right.child(
        div()
            .id(play_id)
            .w(px(28.0))
            .h(px(28.0))
            .flex_shrink_0()
            .rounded(px(14.0))
            .bg(if has_audio {
                theme::accent()
            } else {
                theme::bg_elevated()
            })
            .hover(|s| s.opacity(0.88))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(dispatch.on_click(AppAction::PlaySegment(seg.clone())))
            .child(icon_colored(
                "play",
                12.0,
                if has_audio {
                    theme::bg_base()
                } else {
                    theme::text_muted()
                },
            )),
    );

    panel_card()
        .p(px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(meta)
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_primary())
                        .child(seg.text.clone()),
                ),
        )
        .child(right)
        .into_any_element()
}

pub fn auditioning_line(snap: &WorkspaceSnapshot, seg: &SegmentItem) -> bool {
    snap.audition_line
        .as_deref()
        .is_some_and(|key| key == format!("{}:{}", seg.chapter_id, seg.line_id))
}
