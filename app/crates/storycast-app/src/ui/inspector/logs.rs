//! Live logs inspector tab.

use crate::dispatch::{AppAction, Dispatch};
use crate::state::{LogFilterLevel, WorkspaceSnapshot};
use crate::theme;
use crate::ui::widgets::{section_title, status_dot};
use bm_protocol::LogLevel;
use gpui::{div, prelude::*, px, AnyElement};

pub fn render(
    snap: &WorkspaceSnapshot,
    filter: LogFilterLevel,
    dispatch: &Dispatch,
) -> AnyElement {
    let mut filter_bar = div().flex().items_center().gap(px(4.0));
    for lvl in [
        LogFilterLevel::All,
        LogFilterLevel::WarnPlus,
        LogFilterLevel::ErrorOnly,
    ] {
        let active = filter == lvl;
        filter_bar = filter_bar.child(
            div()
                .id(gpui::SharedString::from(format!("log-flt-{}", lvl.label())))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .bg(if active {
                    theme::bg_elevated()
                } else {
                    theme::bg_surface()
                })
                .border_1()
                .border_color(if active {
                    theme::accent()
                } else {
                    theme::border()
                })
                .text_size(px(10.0))
                .text_color(if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::SetInspectorLogFilter(lvl)))
                .child(lvl.label()),
        );
    }

    let mut list = div().flex().flex_col().gap(px(5.0));
    let mut shown = 0usize;
    for rec in snap.logs.iter().rev() {
        let keep = match filter {
            LogFilterLevel::All => true,
            LogFilterLevel::WarnPlus => matches!(rec.level, LogLevel::Warn | LogLevel::Error),
            LogFilterLevel::ErrorOnly => rec.level == LogLevel::Error,
        };
        if !keep {
            continue;
        }
        shown += 1;
        if shown > 40 {
            break;
        }
        let color = match rec.level {
            LogLevel::Error => theme::status_err(),
            LogLevel::Warn => theme::status_warn(),
            LogLevel::Info => theme::accent(),
            LogLevel::Debug => theme::status_idle(),
        };
        list = list.child(
            div()
                .p(px(8.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_dot(color))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_muted())
                                .child(rec.kind.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(rec.message.clone()),
                ),
        );
    }
    let body: AnyElement = if shown == 0 {
        div()
            .text_size(px(11.0))
            .text_color(theme::text_muted())
            .child("No matching log events.")
            .into_any_element()
    } else {
        list.into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title("LIVE LOGS"))
                .child(filter_bar),
        )
        .child(body)
        .into_any_element()
}
