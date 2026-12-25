//! Persistent bottom mini-player bar.

use crate::audio::PlayerSnapshot;
use crate::theme;
use crate::ui::widgets::status_dot;
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_player_bar(
    snap: &PlayerSnapshot,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_back: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_fwd: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_speed: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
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
    let play_label = if snap.playing { "Pause" } else { "Play" };
    let dot_color = if snap.playing {
        theme::status_ok()
    } else if snap.error.is_some() {
        theme::status_err()
    } else {
        theme::status_idle()
    };

    div()
        .h(px(54.0))
        .w_full()
        .px(px(16.0))
        .bg(theme::bg_surface())
        .border_t_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .w(px(280.0))
                .child(status_dot(dot_color))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme::text_primary())
                                .child(snap.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(
                                    snap.error
                                        .clone()
                                        .unwrap_or_else(|| snap.subtitle.clone()),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("player-back")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(theme::border())
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .cursor_pointer()
                                .on_click(on_back)
                                .child("-5s"),
                        )
                        .child(
                            div()
                                .id("player-toggle")
                                .px(px(14.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(theme::accent())
                                .text_size(px(11.0))
                                .text_color(theme::bg_base())
                                .cursor_pointer()
                                .on_click(on_toggle)
                                .child(play_label),
                        )
                        .child(
                            div()
                                .id("player-fwd")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(theme::border())
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .cursor_pointer()
                                .on_click(on_fwd)
                                .child("+5s"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .w_full()
                        .max_w(px(420.0))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(pos_text),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(4.0))
                                .rounded_full()
                                .bg(theme::bg_elevated())
                                .child(
                                    div()
                                        .h_full()
                                        .w(px((pct * 320.0) as f32))
                                        .rounded_full()
                                        .bg(theme::accent()),
                                ),
                        )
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
                .w(px(90.0))
                .flex()
                .justify_end()
                .child(
                    div()
                        .id("player-speed")
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border())
                        .text_size(px(11.0))
                        .text_color(theme::text_secondary())
                        .cursor_pointer()
                        .on_click(on_speed)
                        .child(speed_label),
                ),
        )
        .into_any_element()
}

fn format_mmss(total_secs: u64) -> String {
    format!("{:02}:{:02}", total_secs / 60, total_secs % 60)
}
