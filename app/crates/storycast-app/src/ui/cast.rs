//! Characters & Cast Studio view: character roster, paginated segment browser,
//! playback trigger, and dry-run impact preview for Replace Voice / Merge.

use crate::client::SegmentItem;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::widgets::{badge, chip, empty_state, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};

#[allow(clippy::too_many_arguments)]
pub fn render_cast(
    snap: &WorkspaceSnapshot,
    selected_character_id: Option<&str>,
    on_select_character: impl Fn(String, &mut gpui::App) + 'static,
    on_play_segment: impl Fn(SegmentItem, &mut gpui::App) + 'static,
    on_preview_voice: impl Fn(String, &mut gpui::App) + 'static,
    on_preview_merge: impl Fn(String, &mut gpui::App) + 'static,
    on_confirm_impact: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_dismiss_impact: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(16.0))
                        .text_color(theme::text_primary())
                        .child("Cast Studio"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(format!("{} characters indexed", snap.characters.len())),
                ),
        );

    if snap.characters.is_empty() {
        return div()
            .flex_1()
            .h_full()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(header)
            .child(empty_state(
                "No characters indexed yet",
                "Attach a running Inductor with digested chapters to browse characters, preview lines, and edit voices.",
            ))
            .into_any_element();
    }

    let on_sel = std::rc::Rc::new(on_select_character);
    let mut roster = div().w(px(260.0)).flex().flex_col().gap(px(6.0)).child(section_title("CHARACTERS"));
    for ch in &snap.characters {
        let selected = selected_character_id == Some(ch.id.as_str());
        let id = ch.id.clone();
        let cb = on_sel.clone();
        roster = roster.child(
            panel_card()
                .id(gpui::SharedString::from(format!("char-{}", ch.id)))
                .p(px(10.0))
                .border_color(if selected {
                    theme::accent()
                } else {
                    theme::border()
                })
                .cursor_pointer()
                .on_click(move |_, _, app| cb(id.clone(), app))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme::text_primary())
                                .child(ch.name.clone()),
                        )
                        .child(chip(format!("{} segs", ch.segment_count))),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(ch.voice.clone().unwrap_or_else(|| "Unassigned voice".to_owned())),
                ),
        );
    }

    let selected = selected_character_id.and_then(|id| snap.characters.iter().find(|c| c.id == id));
    let mut detail = div().flex_1().flex().flex_col().gap(px(12.0));

    if let Some((action, impact)) = &snap.pending_impact {
        detail = detail.child(
            panel_card()
                .p(px(12.0))
                .border_color(theme::status_warn())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(badge("Impact Preview", theme::status_warn()))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .child(format!(
                                    "{action}: {} segment(s) across {} chapter(s) would be invalidated.",
                                    impact.affected_segments, impact.affected_chapters
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("cast-confirm-impact")
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .bg(theme::status_warn())
                                .text_size(px(11.0))
                                .text_color(theme::bg_base())
                                .cursor_pointer()
                                .on_click(on_confirm_impact)
                                .child("Confirm"),
                        )
                        .child(
                            div()
                                .id("cast-dismiss-impact")
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(theme::border())
                                .text_size(px(11.0))
                                .text_color(theme::text_primary())
                                .cursor_pointer()
                                .on_click(on_dismiss_impact)
                                .child("Dismiss"),
                        ),
                ),
        );
    }

    if let Some(ch) = selected {
        let id_voice = ch.id.clone();
        let id_merge = ch.id.clone();
        detail = detail.child(
            panel_card()
                .p(px(14.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .text_color(theme::text_primary())
                                .child(ch.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "{} segments · {} chapters · voice: {}",
                                    ch.segment_count,
                                    ch.chapter_count,
                                    ch.voice.as_deref().unwrap_or("none")
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("cast-preview-voice")
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(theme::accent())
                                .text_size(px(11.0))
                                .text_color(theme::accent())
                                .cursor_pointer()
                                .on_click(move |_, _, app| on_preview_voice(id_voice.clone(), app))
                                .child("Replace Voice (Preview)"),
                        )
                        .child(
                            div()
                                .id("cast-preview-merge")
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(theme::border_strong())
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .cursor_pointer()
                                .on_click(move |_, _, app| on_preview_merge(id_merge.clone(), app))
                                .child("Merge (Preview)"),
                        ),
                ),
        );
    }

    detail = detail.child(section_title("SEGMENTS"));
    if let Some(page) = &snap.segments {
        if page.items.is_empty() {
            detail = detail.child(empty_state(
                "No segments for this character",
                "Run digest and speak steps to populate dialogue previews.",
            ));
        } else {
            let on_play = std::rc::Rc::new(on_play_segment);
            let mut list = div().flex().flex_col().gap(px(6.0));
            for seg in page.items.iter().take(40) {
                let seg_play = seg.clone();
                let cb = on_play.clone();
                let label = format!("Ch {} · {}", seg.chapter_ordinal, seg.line_id);
                list = list.child(
                    panel_card()
                        .p(px(10.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(chip(label))
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(theme::text_muted())
                                                .child(
                                                    seg.duration
                                                        .map(|d| format!("{d:.1}s"))
                                                        .unwrap_or_else(|| "—".to_owned()),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(theme::text_primary())
                                        .child(seg.text.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id(gpui::SharedString::from(format!(
                                    "play-{}-{}",
                                    seg.chapter_id, seg.line_id
                                )))
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .bg(theme::accent())
                                .text_size(px(11.0))
                                .text_color(theme::bg_base())
                                .cursor_pointer()
                                .on_click(move |_, _, app| cb(seg_play.clone(), app))
                                .child("Play"),
                        ),
                );
            }
            detail = detail.child(list);
        }
    } else {
        detail = detail.child(empty_state(
            "Select a character",
            "Click a character on the left to load paginated dialogue segments.",
        ));
    }

    div()
        .flex_1()
        .h_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(header)
        .child(div().flex_1().flex().gap(px(16.0)).child(roster).child(detail))
        .into_any_element()
}
