//! Persistent bottom-right chronological Fleet Event Log panel.

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::EntityRef;
use crate::icons::icon_colored;
use crate::state::{FleetLogFilter, TaskStage, WorkspaceSnapshot};
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, MouseButton};

#[allow(clippy::too_many_arguments)]
pub(super) fn render_log_panel(
    snap: &WorkspaceSnapshot,
    fleet_feed_open: bool,
    fleet_feed_tall: bool,
    fleet_log_filter: FleetLogFilter,
    fleet_log_scroll: &gpui::ScrollHandle,
    fleet_log_unread: usize,
    fleet_log_at_bottom: bool,
    dispatch: &Dispatch,
) -> AnyElement {
    let filtered_logs: Vec<&bm_protocol::LogRecord> = snap
        .logs
        .iter()
        .filter(|l| !l.message.is_empty())
        .filter(|l| match fleet_log_filter {
            FleetLogFilter::All => true,
            FleetLogFilter::Jobs => l.kind.starts_with("job.") || l.kind.starts_with("run."),
            FleetLogFilter::Errors => {
                l.level == bm_protocol::LogLevel::Error || l.kind.ends_with(".fail")
            }
        })
        .collect();
    let total_entries = filtered_logs.len();

    if !fleet_feed_open {
        return div()
            .id("fleet-log-reopen")
            .absolute()
            .bottom(px(14.0))
            .right(px(14.0))
            .px(px(10.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .bg(gpui::rgba(0x0b0d10ee))
            .border_1()
            .border_color(theme::border_strong())
            .hover(|s| s.bg(theme::bg_elevated()))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(dispatch.on_click(AppAction::ToggleFleetLog))
            .child(icon_colored("scroll-text", 13.0, theme::text_secondary()))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_secondary())
                    .child(format!("{total_entries}")),
            )
            .into_any_element();
    }

    let mut flt_row = div().flex().items_center().gap(px(2.0));
    for f in [
        FleetLogFilter::All,
        FleetLogFilter::Jobs,
        FleetLogFilter::Errors,
    ] {
        let active = fleet_log_filter == f;
        flt_row = flt_row.child(
            div()
                .id(gpui::SharedString::from(format!("flog-flt-{}", f.label())))
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(3.0))
                .bg(if active {
                    theme::bg_elevated()
                } else {
                    gpui::rgba(0x00000000)
                })
                .hover(|s| s.bg(theme::bg_hover()))
                .text_size(px(10.0))
                .text_color(if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::SetFleetLogFilter(f)))
                .child(f.label()),
        );
    }

    let header = div()
        .h(px(30.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(icon_colored("scroll-text", 12.0, theme::text_muted()))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text_primary())
                        .child("Log"),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(format!("{total_entries}")),
                ),
        )
        .child(flt_row)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(
                    div()
                        .id("fleet-log-tall")
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ToggleFleetLogTall))
                        .child(icon_colored(
                            if fleet_feed_tall {
                                "chevron-down"
                            } else {
                                "chevron-up"
                            },
                            12.0,
                            theme::text_muted(),
                        )),
                )
                .child(
                    div()
                        .id("fleet-log-hide")
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ToggleFleetLog))
                        .child(icon_colored("x", 12.0, theme::text_muted())),
                ),
        );

    let mut lines_col = div()
        .id("bg3-fleet-log-scroll")
        .track_scroll(fleet_log_scroll)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(10.0))
        .py(px(6.0))
        .flex()
        .flex_col()
        .gap(px(3.0));

    if filtered_logs.is_empty() {
        lines_col = lines_col.child(
            div()
                .py(px(8.0))
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No events yet."),
        );
    } else {
        let start = filtered_logs.len().saturating_sub(250);
        for (idx, rec) in filtered_logs[start..].iter().enumerate() {
            let ts_short = short_hhmmss(&rec.ts);
            let is_err = rec.level == bm_protocol::LogLevel::Error;
            let stage_opt = rec.step.as_deref().and_then(TaskStage::from_step);
            let tag_col = if is_err {
                theme::status_err()
            } else if let Some(st) = stage_opt {
                st.color()
            } else if rec.kind.starts_with("worker.") {
                theme::status_ok()
            } else {
                theme::accent()
            };
            let actor = rec
                .worker_alias
                .as_deref()
                .map(|a| format!("@{a}"))
                .unwrap_or_else(|| "conductor".to_owned());
            let detail = rec
                .message
                .strip_prefix(&format!("{actor} · "))
                .or_else(|| rec.message.strip_prefix(&format!("{actor}: ")))
                .unwrap_or(&rec.message)
                .to_owned();
            let ch_ord = rec
                .chapter
                .as_ref()
                .and_then(|c| c.ordinal)
                .map(|n| n as usize);
            let mut line = div()
                .id(gpui::SharedString::from(format!("bg3-log-{idx}")))
                .w_full()
                .py(px(3.0))
                .px(px(4.0))
                .border_b_1()
                .border_color(gpui::rgba(0xffffff0a))
                .flex()
                .items_start()
                .gap(px(7.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(ts_short),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(tag_col)
                        .child(actor),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.0))
                        .text_color(if is_err {
                            theme::status_err()
                        } else {
                            theme::text_secondary()
                        })
                        .child(detail),
                );
            if let Some(ord) = ch_ord {
                line = line
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::rgba(0xffffff0e)))
                    .on_click(dispatch.on_click(AppAction::Inspect(EntityRef::Chapter(ord))));
            }
            lines_col = lines_col.child(line);
        }
    }

    let mut log_body_wrap = div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(lines_col);

    if !fleet_log_at_bottom || fleet_log_unread > 0 {
        let mut jump_btn = div()
            .id("fleet-log-jump-bottom")
            .absolute()
            .bottom(px(8.0))
            .right(px(10.0))
            .px(px(8.0))
            .h(px(24.0))
            .rounded(px(12.0))
            .bg(theme::bg_elevated())
            .border_1()
            .border_color(if fleet_log_unread > 0 {
                theme::accent()
            } else {
                theme::border_strong()
            })
            .hover(|s| s.bg(theme::bg_hover()))
            .shadow_md()
            .flex()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .on_click(dispatch.on_click(AppAction::ScrollFleetLogBottom))
            .child(icon_colored(
                "chevron-down",
                12.0,
                if fleet_log_unread > 0 {
                    theme::accent()
                } else {
                    theme::text_primary()
                },
            ));
        if fleet_log_unread > 0 {
            jump_btn = jump_btn.child(
                div()
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::accent())
                    .child(format!("{fleet_log_unread}")),
            );
        }
        log_body_wrap = log_body_wrap.child(jump_btn);
    }

    div()
        .id("fleet-bg3-log")
        .absolute()
        .bottom(px(14.0))
        .right(px(14.0))
        .w(px(440.0))
        .h(if fleet_feed_tall {
            px(400.0)
        } else {
            px(220.0)
        })
        .rounded(px(6.0))
        .bg(gpui::rgba(0x0b0d10ee))
        .border_1()
        .border_color(theme::border_strong())
        .shadow_lg()
        .flex()
        .flex_col()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(log_body_wrap)
        .into_any_element()
}

fn short_hhmmss(ts: &str) -> String {
    if let Some((_, rest)) = ts.split_once('T') {
        let trimmed = rest.trim_end_matches('Z');
        if trimmed.len() >= 8 {
            return trimmed[..8].to_owned();
        }
    }
    "--:--:--".to_owned()
}
