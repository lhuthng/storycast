//! Floating 2-row audio player card:
//! Top row: title, transport controls + scrubber, speed, expand, close.
//! Bottom row: dialogue preview (clamped by default, expandable with chevron).

use crate::audio::PlayerSnapshot;
use crate::icons::icon_colored;
use crate::theme;
use crate::ui::widgets::status_dot;
use gpui::{div, prelude::*, px, AnyElement};

#[allow(clippy::too_many_arguments)]
pub fn render_player_bar(
    snap: &PlayerSnapshot,
    expanded: bool,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_back: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_fwd: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_seek_ratio: impl Fn(f64, &mut gpui::App) + 'static,
    on_speed: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_toggle_expand: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_close: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let pct = match snap.duration {
        Some(dur) if dur.as_secs_f64() > 0.0 => {
            (snap.position.as_secs_f64() / dur.as_secs_f64()).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };
    let pos_text = format_mmss(snap.position.as_secs());
    let dur_text = snap
        .duration
        .map(|d| format_mmss(d.as_secs()))
        .unwrap_or_else(|| "--:--".to_owned());
    let speed_label = format!("{}x", snap.speed);
    let play_icon = if snap.playing { "pause" } else { "play" };
    let dot_color = if snap.playing {
        theme::status_ok()
    } else if snap.error.is_some() {
        theme::status_err()
    } else {
        theme::status_idle()
    };

    let dialogue_raw = snap.error.as_deref().unwrap_or(snap.subtitle.as_str()).trim();
    let has_dialogue = !dialogue_raw.is_empty();
    let is_long = dialogue_raw.len() > 140 || dialogue_raw.contains('\n');
    let preview_text = if expanded {
        dialogue_raw.to_owned()
    } else {
        let collapsed: String = dialogue_raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.chars().count() > 150 {
            let cut: String = collapsed.chars().take(150).collect();
            format!("{cut}…")
        } else {
            collapsed
        }
    };

    let top_row = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .overflow_hidden()
                .child(status_dot(dot_color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text_primary())
                        .child(snap.title.clone()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("player-back")
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(on_back)
                        .child(icon_colored("skip-back", 12.0, theme::text_secondary())),
                )
                .child(
                    div()
                        .id("player-toggle")
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded_full()
                        .bg(theme::accent())
                        .hover(|s| s.opacity(0.9))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(on_toggle)
                        .child(icon_colored(play_icon, 12.0, theme::bg_base())),
                )
                .child(
                    div()
                        .id("player-fwd")
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(on_fwd)
                        .child(icon_colored("skip-forward", 12.0, theme::text_secondary())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .w(px(176.0))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(pos_text),
                        )
                        .child({
                            let on_seek = std::rc::Rc::new(on_seek_ratio);
                            let mut track = div()
                                .relative()
                                .flex_1()
                                .h(px(14.0))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(4.0))
                                        .rounded_full()
                                        .bg(theme::border_strong())
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(px((pct * 116.0) as f32))
                                                .rounded_full()
                                                .bg(theme::accent()),
                                        ),
                                );
                            // 20 invisible hit slices across the track for accurate click-to-seek.
                            let mut hit_row = div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center();
                            for step in 0..20 {
                                let ratio = (step as f64 + 0.5) / 20.0;
                                let cb = on_seek.clone();
                                hit_row = hit_row.child(
                                    div()
                                        .id(gpui::SharedString::from(format!("seek-{step}")))
                                        .flex_1()
                                        .h_full()
                                        .on_click(move |_, _, app| cb(ratio, app)),
                                );
                            }
                            track = track.child(hit_row);
                            track
                        })
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(dur_text),
                        ),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .id("player-speed")
                        .px(px(6.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::border())
                        .text_size(px(10.0))
                        .text_color(theme::text_secondary())
                        .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                        .cursor_pointer()
                        .on_click(on_speed)
                        .child(speed_label),
                )
                .child(
                    div()
                        .id("player-close")
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(on_close)
                        .child(icon_colored("x", 12.0, theme::text_muted())),
                ),
        );

    let mut card = div()
        .w(px(640.0))
        .max_w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(12.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::border_strong())
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(top_row);

    if has_dialogue {
        let mut text_box = div()
            .id("player-dialogue-scroll")
            .flex_1()
            .min_w_0()
            .text_size(px(11.0))
            .text_color(if snap.error.is_some() {
                theme::status_err()
            } else {
                theme::text_secondary()
            });
        if expanded {
            text_box = text_box.max_h(px(160.0)).overflow_y_scroll();
        } else {
            text_box = text_box.max_h(px(34.0)).overflow_hidden();
        }

        let mut bottom_row = div()
            .w_full()
            .pt(px(8.0))
            .border_t_1()
            .border_color(theme::border())
            .flex()
            .items_start()
            .justify_between()
            .gap(px(8.0))
            .child(text_box.child(preview_text));

        if is_long || expanded {
            bottom_row = bottom_row.child(
                div()
                    .id("player-expand")
                    .w(px(22.0))
                    .h(px(22.0))
                    .flex_shrink_0()
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(on_toggle_expand)
                    .child(icon_colored(
                        if expanded {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        },
                        13.0,
                        theme::text_muted(),
                    )),
            );
        }

        card = card.child(bottom_row);
    }

    card.into_any_element()
}

fn format_mmss(total_secs: u64) -> String {
    format!("{:02}:{:02}", total_secs / 60, total_secs % 60)
}
