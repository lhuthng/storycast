//! Cast Studio view: character roster, paginated segment browser, shared playback & modal triggers.

use crate::audio::{PlaybackScope, PlayerSnapshot};
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, Tone};
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::dialogue::render_dialogue_row;
use crate::ui::widgets::{action_btn, badge, chip, empty_state, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement, MouseButton};

pub fn render_cast(
    snap: &WorkspaceSnapshot,
    selected_character_id: Option<&str>,
    cast_loading: bool,
    segments_loading: bool,
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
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
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child("Cast Studio"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(if cast_loading && snap.characters.is_empty() {
                            "Loading characters…".to_owned()
                        } else {
                            format!("{} characters indexed", snap.characters.len())
                        }),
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
            .child(div().flex_1().flex().items_center().justify_center().child(
                empty_state(
                    "users",
                    if cast_loading {
                        "Loading cast…"
                    } else {
                        "No characters"
                    },
                ),
            ))
            .into_any_element();
    }

    let mut roster = div()
        .id("cast-roster-scroll")
        .w(px(260.0))
        .h_full()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_title("CHARACTERS"));
    for ch in &snap.characters {
        let selected = selected_character_id == Some(ch.id.as_str());
        let id_ctx = ch.id.clone();
        let d_ctx = dispatch.clone();
        roster = roster.child(
            panel_card()
                .id(gpui::SharedString::from(format!("char-{}", ch.id)))
                .p(px(10.0))
                .border_color(if selected {
                    theme::accent()
                } else {
                    theme::border()
                })
                .bg(if selected {
                    theme::bg_elevated()
                } else {
                    theme::bg_surface()
                })
                .hover(|s| s.bg(theme::bg_elevated()))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::SelectCharacter(ch.id.clone())))
                .on_mouse_down(MouseButton::Right, move |ev, _, app| {
                    d_ctx.emit(
                        AppAction::OpenContextMenu {
                            target: EntityRef::Character(id_ctx.clone()),
                            pos: ev.position,
                        },
                        app,
                    );
                })
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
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
                        .child(
                            ch.voice
                                .clone()
                                .unwrap_or_else(|| "Unassigned voice".to_owned()),
                        ),
                ),
        );
    }

    let selected = selected_character_id.and_then(|id| snap.characters.iter().find(|c| c.id == id));
    let mut detail = div()
        .id("cast-detail-scroll")
        .flex_1()
        .h_full()
        .min_h_0()
        .min_w_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(12.0));

    if let Some(ch) = selected {
        detail = detail.child(
            panel_card()
                .p(px(14.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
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
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(theme::text_primary())
                                        .child(ch.name.clone()),
                                )
                                .child(if ch.pinned {
                                    badge("Pinned", theme::status_ok()).into_any_element()
                                } else {
                                    div().into_any_element()
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "{} segs · {} chs · {}",
                                    ch.segment_count,
                                    ch.chapter_count,
                                    ch.voice.as_deref().unwrap_or("unassigned")
                                )),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "cast-open-voice-studio",
                            "volume-2",
                            "Replace Voice",
                            Tone::Accent,
                            dispatch,
                            AppAction::OpenVoiceStudioForCharacter(ch.id.clone()),
                        ))
                        .child(action_btn(
                            "cast-open-merge",
                            "users",
                            "Merge Into…",
                            Tone::Neutral,
                            dispatch,
                            AppAction::OpenCastMergeModal(ch.id.clone()),
                        )),
                ),
        );
    }

    detail = detail.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_title("SEGMENTS"))
            .child(if segments_loading {
                badge("Loading…", theme::status_warn()).into_any_element()
            } else {
                div().into_any_element()
            }),
    );

    let page_matches = snap
        .segments
        .as_ref()
        .filter(|p| selected_character_id.is_none_or(|cid| p.character_id == cid));

    if let Some(page) = page_matches {
        if page.items.is_empty() {
            detail = detail.child(empty_state("users", "No segments"));
        } else {
            let scope = PlaybackScope::CharacterSegments {
                character_id: page.character_id.clone(),
            };
            let mut list = div().flex().flex_col().gap(px(6.0));
            for (idx, seg) in page.items.iter().enumerate() {
                list = list.child(render_dialogue_row(
                    seg,
                    idx,
                    false,
                    true,
                    scope.clone(),
                    "cast",
                    player,
                    dispatch,
                ));
            }
            if page.next_cursor.is_some() {
                list = list.child(
                    div()
                        .id("cast-load-more")
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::border_strong())
                        .hover(|s| s.bg(theme::bg_elevated()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0))
                        .text_color(theme::text_secondary())
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::LoadMoreSegments))
                        .child(format!("Load more ({}/{})", page.items.len(), page.total)),
                );
            }
            detail = detail.child(list);
        }
    } else if segments_loading {
        detail = detail.child(empty_state("users", "Loading segments…"));
    } else {
        detail = detail.child(empty_state("users", "Select a character"));
    }

    div()
        .flex_1()
        .h_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .gap(px(16.0))
                .child(roster)
                .child(detail),
        )
        .into_any_element()
}
