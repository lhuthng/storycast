//! Shared dialogue segment row & `DialogueEntry` trait used by Cast Studio and Chapter Composition.

use crate::audio::{PlaybackScope, PlayerSnapshot};
use crate::client::SegmentItem;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, SegmentRef};
use crate::icons::icon_colored;
use crate::theme;
use crate::ui::widgets::{badge, chip, panel_card};
use gpui::{div, prelude::*, px, AnyElement, MouseButton};

/// Common interface shared by dialogue segments across Chapter Composition and Cast Studio.
pub trait DialogueEntry {
    fn segment_key(&self) -> String;
    fn is_narrator(&self) -> bool;
    fn line_label(&self) -> String;
    fn speaker_display(&self) -> &str;
    fn voice_name(&self) -> Option<&str>;
    fn mood_tags(&self) -> &[String];
    fn text_body(&self) -> &str;
    fn duration_secs(&self) -> Option<f64>;
    fn has_audio(&self) -> bool;
    fn is_stale(&self) -> bool;
    fn to_segment_ref(&self) -> SegmentRef;
}

impl DialogueEntry for SegmentItem {
    fn segment_key(&self) -> String {
        format!("seg:{}:{}", self.chapter_id, self.line_id)
    }

    fn is_narrator(&self) -> bool {
        self.speaker.eq_ignore_ascii_case("narrator")
            || self.speaker_name.eq_ignore_ascii_case("narrator")
    }

    fn line_label(&self) -> String {
        let line_num = self.line_id.rsplit(':').next().unwrap_or(&self.line_id);
        let short = line_num.rsplit('#').next().unwrap_or(line_num);
        if short.eq_ignore_ascii_case("title") {
            "Title".to_owned()
        } else {
            format!("Line {short}")
        }
    }

    fn speaker_display(&self) -> &str {
        if self.speaker_name.is_empty() {
            &self.speaker
        } else {
            &self.speaker_name
        }
    }

    fn voice_name(&self) -> Option<&str> {
        self.voice.as_deref().filter(|v| !v.trim().is_empty())
    }

    fn mood_tags(&self) -> &[String] {
        &self.mood
    }

    fn text_body(&self) -> &str {
        &self.text
    }

    fn duration_secs(&self) -> Option<f64> {
        self.duration
    }

    fn has_audio(&self) -> bool {
        self.audio_hash.is_some()
    }

    fn is_stale(&self) -> bool {
        self.stale
    }

    fn to_segment_ref(&self) -> SegmentRef {
        SegmentRef {
            chapter_id: self.chapter_id.clone(),
            chapter_ordinal: self.chapter_ordinal,
            chapter_title: self.chapter_title.clone(),
            line_id: self.line_id.clone(),
            speaker: self.speaker.clone(),
            speaker_name: self.speaker_display().to_owned(),
            voice: self.voice.clone(),
            text: self.text.clone(),
            audio_hash: self.audio_hash.clone(),
            duration: self.duration,
        }
    }
}

/// Renders one dialogue segment card with live playback state and `...` context menu.
#[allow(clippy::too_many_arguments)]
pub fn render_dialogue_row(
    seg: &SegmentItem,
    index: usize,
    show_speaker: bool,
    show_chapter: bool,
    scope: PlaybackScope,
    scope_prefix: &str,
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let key = seg.segment_key();
    let is_active = player.active_key.as_deref() == Some(key.as_str());
    let is_playing = is_active && player.playing;
    let is_loading = is_active && player.loading;
    let is_narrator = seg.is_narrator();
    let has_audio = seg.has_audio();

    let mut meta = div().flex().items_center().flex_wrap().gap(px(5.0));

    if show_speaker {
        let speaker = seg.speaker_display();
        if !speaker.is_empty() {
            if is_narrator {
                meta = meta.child(badge("Narrator", theme::text_muted()));
            } else {
                meta = meta.child(badge(speaker.to_owned(), theme::accent()));
            }
        }
    }

    let line_chip = if show_chapter {
        if seg.chapter_title.is_empty() {
            format!("#{} · {}", seg.chapter_ordinal, seg.line_label())
        } else {
            format!(
                "#{} {} · {}",
                seg.chapter_ordinal,
                seg.chapter_title,
                seg.line_label()
            )
        }
    } else {
        seg.line_label()
    };
    meta = meta.child(chip(line_chip));

    if let Some(voice) = seg.voice_name() {
        meta = meta.child(
            div()
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(theme::bg_base())
                .border_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon_colored("volume-2", 10.0, theme::text_muted()))
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_secondary())
                        .child(voice.to_owned()),
                ),
        );
    }

    for tag in seg.mood_tags() {
        if !tag.trim().is_empty() {
            meta = meta.child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(gpui::rgb(0x1f1c2e))
                    .border_1()
                    .border_color(gpui::rgb(0x3b335c))
                    .text_size(px(9.0))
                    .text_color(gpui::rgb(0xc4b5fd))
                    .child(tag.clone()),
            );
        }
    }

    if seg.is_stale() {
        meta = meta.child(badge("stale", theme::status_warn()));
    }

    meta = meta.child(
        div()
            .text_size(px(10.0))
            .text_color(theme::text_muted())
            .child(
                seg.duration_secs()
                    .map(|d| format!("{d:.1}s"))
                    .unwrap_or_else(|| "—".to_owned()),
            ),
    );

    let play_id = gpui::SharedString::from(format!(
        "{scope_prefix}-play-{index}-{}",
        seg.line_id
    ));
    let play_bg = if is_loading {
        theme::status_warn()
    } else if is_active {
        theme::status_ok()
    } else if has_audio {
        theme::accent()
    } else {
        theme::bg_elevated()
    };
    let play_icon = if is_playing { "pause" } else { "play" };
    let play_fg = if has_audio || is_active {
        theme::bg_base()
    } else {
        theme::text_muted()
    };

    let seg_ref = seg.to_segment_ref();
    let d_more = dispatch.clone();
    let more_id = gpui::SharedString::from(format!(
        "{scope_prefix}-more-{index}-{}",
        seg.line_id
    ));

    let right = div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .id(play_id)
                .w(px(28.0))
                .h(px(28.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(play_bg)
                .hover(|s| s.opacity(0.88))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::PlaySegmentInScope {
                    scope,
                    segment: seg.clone(),
                }))
                .child(icon_colored(play_icon, 11.0, play_fg)),
        )
        .child(
            div()
                .id(more_id)
                .w(px(26.0))
                .h(px(26.0))
                .flex_shrink_0()
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border())
                .hover(|s| s.bg(theme::bg_hover()).border_color(theme::border_strong()))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |ev, _, app| {
                    app.stop_propagation();
                    d_more.emit(
                        AppAction::OpenContextMenu {
                            target: EntityRef::Segment(Box::new(seg_ref.clone())),
                            pos: ev.position,
                        },
                        app,
                    );
                })
                .child(icon_colored("more-horizontal", 13.0, theme::text_secondary())),
        );

    let mut card = panel_card()
        .p(px(10.0))
        .bg(if is_narrator && show_speaker {
            theme::bg_base()
        } else {
            theme::bg_surface()
        })
        .border_color(if is_active {
            theme::accent()
        } else if is_narrator && show_speaker {
            theme::border()
        } else {
            theme::border_strong()
        })
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.0));

    if show_speaker {
        let strip_col = if is_narrator {
            theme::border_strong()
        } else {
            theme::accent()
        };
        card = card.child(
            div()
                .w(px(3.0))
                .h(px(36.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(strip_col),
        );
    }

    card.child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(meta)
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(if is_narrator && show_speaker {
                        theme::text_secondary()
                    } else {
                        theme::text_primary()
                    })
                    .child(seg.text_body().to_owned()),
            ),
    )
    .child(right)
    .into_any_element()
}
