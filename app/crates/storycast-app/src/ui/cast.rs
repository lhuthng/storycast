//! Characters & Cast Studio view: character roster, paginated segment browser,
//! playback trigger, and dry-run impact preview for Replace Voice / Merge.

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::EntityRef;
use crate::icons::icon_colored;
use crate::state::{CastPicker, WorkspaceSnapshot};
use crate::theme;
use crate::ui::dialogue::render_dialogue_row;
use crate::ui::widgets::{badge, chip, empty_state, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement, MouseButton};

#[allow(clippy::too_many_arguments)]
pub fn render_cast(
    snap: &WorkspaceSnapshot,
    selected_character_id: Option<&str>,
    picker: Option<&CastPicker>,
    dispatch: &Dispatch,
    on_select_character: impl Fn(String, &mut gpui::App) + 'static,
    on_load_more: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_open_picker: impl Fn(Option<CastPicker>, &mut gpui::App) + 'static,
    on_pick_voice: impl Fn(String, String, &mut gpui::App) + 'static,
    on_pick_merge: impl Fn(String, String, &mut gpui::App) + 'static,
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
            .child(div().flex_1().flex().items_center().justify_center().child(empty_state("users", "No characters")))
            .into_any_element();
    }

    let on_sel = std::rc::Rc::new(on_select_character);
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
        let id = ch.id.clone();
        let id_ctx = ch.id.clone();
        let d_ctx = dispatch.clone();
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
                                    "{action}: {} segment(s), {} take(s) across {} chapter(s) would be invalidated.",
                                    impact.affected_segments,
                                    impact.affected_takes,
                                    impact.affected_chapters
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

    let on_picker = std::rc::Rc::new(on_open_picker);
    if let Some(ch) = selected {
        let id_voice = ch.id.clone();
        let id_merge = ch.id.clone();
        let cb_v = on_picker.clone();
        let cb_m = on_picker.clone();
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
                                    "{} segs · {} chs · {}",
                                    ch.segment_count,
                                    ch.chapter_count,
                                    ch.voice.as_deref().unwrap_or("unassigned")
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
                                .hover(|s| s.bg(theme::bg_hover()))
                                .text_size(px(11.0))
                                .text_color(theme::accent())
                                .cursor_pointer()
                                .on_click(move |_, _, app| {
                                    cb_v(
                                        Some(CastPicker::Voice {
                                            character_id: id_voice.clone(),
                                            selected: None,
                                        }),
                                        app,
                                    )
                                })
                                .child("Replace Voice"),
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
                                .hover(|s| s.bg(theme::bg_hover()))
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .cursor_pointer()
                                .on_click(move |_, _, app| {
                                    cb_m(
                                        Some(CastPicker::Merge {
                                            from_id: id_merge.clone(),
                                        }),
                                        app,
                                    )
                                })
                                .child("Merge Into…"),
                        ),
                ),
        );
    }

    if let Some(active_picker) = picker {
        let cb_close = on_picker.clone();
        match active_picker {
            CastPicker::Voice {
                character_id,
                selected,
            } => {
                let on_pv = std::rc::Rc::new(on_pick_voice);
                let mut voice_grid = div().flex().flex_wrap().gap(px(6.0));
                if snap.voices.is_empty() {
                    voice_grid = voice_grid.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_muted())
                            .child("No voice packs found in store."),
                    );
                } else {
                    for v in &snap.voices {
                        let cid = character_id.clone();
                        let vid = v.id.clone();
                        let cb = on_picker.clone();
                        let is_selected = selected.as_deref() == Some(v.id.as_str());
                        let tags = if v.tags.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", v.tags.join(" "))
                        };
                        voice_grid = voice_grid.child(
                            div()
                                .id(gpui::SharedString::from(format!("pick-v-{}", v.id)))
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .bg(if is_selected {
                                    theme::bg_hover()
                                } else {
                                    theme::bg_elevated()
                                })
                                .border_1()
                                .border_color(if is_selected {
                                    theme::accent()
                                } else {
                                    theme::border_strong()
                                })
                                .hover(|s| s.bg(theme::bg_hover()).border_color(theme::accent()))
                                .cursor_pointer()
                                .on_click(move |_, _, app| {
                                    cb(
                                        Some(CastPicker::Voice {
                                            character_id: cid.clone(),
                                            selected: Some(vid.clone()),
                                        }),
                                        app,
                                    )
                                })
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme::text_primary())
                                        .child(v.id.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.0))
                                        .text_color(theme::text_muted())
                                        .child(format!("{}{}", v.pack, tags)),
                                ),
                        );
                    }
                }
                let mut picker_col = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(section_title("CHOOSE VOICE"))
                            .child(
                                div()
                                    .id("cast-picker-close")
                                    .cursor_pointer()
                                    .on_click(move |_, _, app| cb_close(None, app))
                                    .child(icon_colored("x", 13.0, theme::text_muted())),
                            ),
                    )
                    .child(voice_grid);
                if let Some(selected_id) = selected.as_deref() {
                    if let Some(v) = snap.voices.iter().find(|v| v.id == selected_id) {
                        let cid = character_id.clone();
                        let vid = v.id.clone();
                        let cb = on_pv.clone();
                        let mut info = div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme::text_primary())
                                    .child(v.id.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme::text_secondary())
                                    .child(format!("Languages: {}", v.languages.join(", "))),
                            );
                        if !v.tags.is_empty() {
                            info = info.child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme::text_secondary())
                                    .child(format!("Tags: {}", v.tags.join(", "))),
                            );
                        }
                        info = info
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .text_color(theme::text_muted())
                                    .child("Press Try on a segment below to audition this voice."),
                            )
                            .child(
                                div()
                                    .id("cast-apply-voice")
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(theme::accent())
                                    .text_size(px(11.0))
                                    .text_color(theme::bg_base())
                                    .cursor_pointer()
                                    .on_click(move |_, _, app| cb(cid.clone(), vid.clone(), app))
                                    .child("Preview Impact"),
                            );
                        picker_col = picker_col.child(
                            div()
                                .p(px(8.0))
                                .rounded(px(6.0))
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(theme::border())
                                .child(info),
                        );
                    }
                }
                detail = detail.child(
                    panel_card()
                        .p(px(12.0))
                        .border_color(theme::accent())
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(picker_col),
                );
            }
            CastPicker::Merge { from_id } => {
                let on_pm = std::rc::Rc::new(on_pick_merge);
                let mut target_grid = div().flex().flex_wrap().gap(px(6.0));
                for c in snap.characters.iter().filter(|c| &c.id != from_id) {
                    let fid = from_id.clone();
                    let tid = c.id.clone();
                    let cb = on_pm.clone();
                    target_grid = target_grid.child(
                        div()
                            .id(gpui::SharedString::from(format!("pick-m-{}", c.id)))
                            .px(px(9.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(theme::bg_elevated())
                            .border_1()
                            .border_color(theme::border_strong())
                            .hover(|s| s.bg(theme::bg_hover()).border_color(theme::status_warn()))
                            .text_size(px(11.0))
                            .text_color(theme::text_primary())
                            .cursor_pointer()
                            .on_click(move |_, _, app| cb(fid.clone(), tid.clone(), app))
                            .child(c.name.clone()),
                    );
                }
                detail = detail.child(
                    panel_card()
                        .p(px(12.0))
                        .border_color(theme::status_warn())
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(section_title("MERGE INTO CHARACTER"))
                                .child(
                                    div()
                                        .id("cast-picker-close-m")
                                        .cursor_pointer()
                                        .on_click(move |_, _, app| cb_close(None, app))
                                        .child(icon_colored("x", 13.0, theme::text_muted())),
                                ),
                        )
                        .child(target_grid),
                );
            }
        }
    }

    detail = detail.child(section_title("SEGMENTS"));
    if let Some(page) = &snap.segments {
        if page.items.is_empty() {
            detail = detail.child(empty_state("users", "No segments"));
        } else {
            let audition_voice = match picker {
                Some(CastPicker::Voice {
                    selected: Some(voice),
                    ..
                }) => Some(voice.as_str()),
                _ => None,
            };
            let mut list = div().flex().flex_col().gap(px(6.0));
            for seg in &page.items {
                let auditioning = crate::ui::dialogue::auditioning_line(snap, seg);
                list = list.child(render_dialogue_row(
                    seg,
                    false,
                    audition_voice,
                    auditioning,
                    "cast",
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
                        .on_click(on_load_more)
                        .child(format!("Load more ({}/{})", page.items.len(), page.total)),
                );
            }
            detail = detail.child(list);
        }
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
