//! Sleek bottom audio player bar — rendered only when a track is loaded.

use crate::audio::PlayerSnapshot;
use crate::icons::icon_colored;
use crate::theme;
use crate::ui::widgets::status_dot;
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_player_bar(
    snap: &PlayerSnapshot,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_back: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_fwd: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_speed: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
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

    div()
        .h(px(48.0))
        .w_full()
        .px(px(14.0))
        .bg(theme::bg_surface())
        .border_t_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .w(px(240.0))
                .child(status_dot(dot_color))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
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
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .id("player-back")
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme::text_secondary())
                        .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                        .cursor_pointer()
                        .on_click(on_back)
                        .child(icon_colored("skip-back", 13.0, theme::text_secondary())),
                )
                .child(
                    div()
                        .id("player-toggle")
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded_full()
                        .bg(theme::accent())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme::bg_base())
                        .cursor_pointer()
                        .on_click(on_toggle)
                        .child(icon_colored(play_icon, 13.0, theme::bg_base())),
                )
                .child(
                    div()
                        .id("player-fwd")
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme::text_secondary())
                        .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                        .cursor_pointer()
                        .on_click(on_fwd)
                        .child(icon_colored("skip-forward", 13.0, theme::text_secondary())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .w(px(260.0))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(pos_text),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(3.0))
                                .rounded_full()
                                .bg(theme::bg_elevated())
                                .child(
                                    div()
                                        .h_full()
                                        .w(px((pct * 190.0) as f32))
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
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id("player-speed")
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(theme::bg_elevated())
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
                        .text_color(theme::text_muted())
                        .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                        .cursor_pointer()
                        .on_click(on_close)
                        .child(icon_colored("x", 13.0, theme::text_muted())),
                ),
        )
        .into_any_element()
}

fn format_mmss(total_secs: u64) -> String {
    format!("{:02}:{:02}", total_secs / 60, total_secs % 60)
}
