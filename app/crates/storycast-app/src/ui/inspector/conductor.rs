//! Conductor inspector detail pane.

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::modal::ConfirmModalSpec;
use crate::ui::widgets::{
    action_btn, badge, bm_missing_card, chip, panel_card, section_title,
};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render(snap: &WorkspaceSnapshot, dispatch: &Dispatch) -> AnyElement {
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_title("CONDUCTOR STATUS"))
        .child(
            panel_card()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme::text_primary())
                                .child(snap.status_label()),
                        )
                        .child(chip(format!("{} workers", snap.active_worker_count()))),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(
                            snap.conductor_url
                                .clone()
                                .unwrap_or_else(|| "Detached".to_owned()),
                        ),
                ),
        );

    if snap.conductor_online {
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(action_btn(
                    "insp-cond-stop",
                    "power",
                    "Stop Conductor",
                    Tone::Warn,
                    dispatch,
                    AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: "Stop Conductor?".to_owned(),
                        message: "Stop the conductor process (workers remain running).".to_owned(),
                        detail: None,
                        confirm_label: "Stop Conductor".to_owned(),
                        tone: Tone::Warn,
                        action: Box::new(AppAction::ShutdownConductor {
                            shutdown_workers: false,
                        }),
                    })),
                ))
                .child(action_btn(
                    "insp-cond-stop-all",
                    "power",
                    "Stop All",
                    Tone::Err,
                    dispatch,
                    AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                        title: "Stop Conductor & all workers?".to_owned(),
                        message: "Shut down the conductor and terminate every connected worker."
                            .to_owned(),
                        detail: None,
                        confirm_label: "Stop All".to_owned(),
                        tone: Tone::Err,
                        action: Box::new(AppAction::ShutdownConductor {
                            shutdown_workers: true,
                        }),
                    })),
                )),
        );
    } else if !snap.conductor_connecting {
        col = col.child(
            div().flex().items_center().gap(px(6.0)).child(action_btn(
                "insp-cond-start",
                "play",
                "Start Conductor",
                Tone::Ok,
                dispatch,
                AppAction::StartConductor,
            )),
        );
    }

    if snap.bm_missing {
        let msg = snap.bm_missing_msg.as_deref().unwrap_or(
            "bm is not installed on this target — needed to run a conductor or worker.",
        );
        col = col.child(bm_missing_card(
            "insp-bm-download",
            msg,
            snap.bm_downloading,
            dispatch,
        ));
    }

    if let Some(notice) = &snap.stale_notice {
        if !snap.stale_ignored {
            col = col.child(
                panel_card()
                    .p(px(12.0))
                    .border_color(theme::status_warn())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(badge("Stale Detected", theme::status_warn()))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_secondary())
                            .child(notice.clone()),
                    )
                    .child(
                        div()
                            .id("insp-dismiss-stale")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(theme::bg_elevated())
                            .text_size(px(11.0))
                            .text_color(theme::text_primary())
                            .cursor_pointer()
                            .on_click(dispatch.on_click(AppAction::DismissStale))
                            .child("Ignore"),
                    ),
            );
        }
    }

    col.into_any_element()
}
