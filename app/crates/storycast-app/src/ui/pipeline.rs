//! Pipeline view: overall controls, failed filter, and chapter list matrix.

use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::widgets::{badge, chip, empty_state, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_pipeline(
    snap: &WorkspaceSnapshot,
    failed_only: bool,
    on_resume: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_pause: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_stop: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_toggle_failed: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let failed_count = snap
        .logs
        .iter()
        .filter(|l| l.kind == "job.fail")
        .count();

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
                        .child("Pipeline"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(format!(
                            "{} · {} chapters",
                            snap.status_label(),
                            snap.chapters.len()
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("pipe-failed-filter")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(if failed_only {
                            theme::status_err()
                        } else {
                            theme::bg_elevated()
                        })
                        .border_1()
                        .border_color(if failed_only || failed_count > 0 {
                            theme::status_err()
                        } else {
                            theme::border()
                        })
                        .text_size(px(11.0))
                        .text_color(if failed_only {
                            theme::bg_base()
                        } else {
                            theme::text_primary()
                        })
                        .cursor_pointer()
                        .on_click(on_toggle_failed)
                        .child(format!("Failed ({failed_count})")),
                )
                .child(action_btn("pipe-run", "Run", theme::status_ok(), on_resume))
                .child(action_btn("pipe-pause", "Pause", theme::status_warn(), on_pause))
                .child(action_btn("pipe-stop", "Stop", theme::status_err(), on_stop)),
        );

    let body: AnyElement = if snap.chapters.is_empty() {
        empty_state(
            "No chapters loaded",
            "Start the local Inductor to inspect chapters and pipeline progress.",
        )
        .into_any_element()
    } else {
        let mut list = div().flex().flex_col().gap(px(6.0));
        for ch in &snap.chapters {
            if failed_only {
                let has_fail = snap
                    .logs
                    .iter()
                    .any(|l| l.kind == "job.fail" && l.chapter.as_ref().is_some_and(|c| c.ordinal == Some(ch.ordinal as u32)));
                if !has_fail {
                    continue;
                }
            }
            let title = if ch.title.is_empty() {
                format!("Chapter {}", ch.ordinal)
            } else {
                format!("Ch {} · {}", ch.ordinal, ch.title)
            };
            list = list.child(
                panel_card()
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::text_primary())
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(chip("crawl"))
                            .child(chip("digest"))
                            .child(chip("speak"))
                            .child(chip("mix"))
                            .child(badge("Ready", theme::status_idle())),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_title("CHAPTERS"))
            .child(list)
            .into_any_element()
    };

    div()
        .flex_1()
        .h_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(header)
        .child(body)
        .into_any_element()
}

fn action_btn(
    id: &'static str,
    label: &'static str,
    color: gpui::Rgba,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(color)
        .text_size(px(11.0))
        .text_color(color)
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
}
