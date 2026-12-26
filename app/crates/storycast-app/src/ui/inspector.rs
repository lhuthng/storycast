//! Right tabbed Inspector drawer delegating to per-entity modules via `Dispatch`.

pub mod chapter;
pub mod inductor;
pub mod logs;
pub mod worker;

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, Inspectable};
use crate::icons::icon;
use crate::state::{InspectorTab, LogFilterLevel, WorkspaceSnapshot};
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement};

/// Action emitted by the Worker Priority Chain controls.
#[derive(Debug, Clone)]
pub enum ChainAction {
    MoveUp { worker_id: String, step: String },
    MoveDown { worker_id: String, step: String },
    Toggle { worker_id: String, step: String },
}

pub fn render_inspector(
    active_tab: InspectorTab,
    log_filter: LogFilterLevel,
    snap: &WorkspaceSnapshot,
    selected_entity: Option<&EntityRef>,
    dispatch: &Dispatch,
) -> AnyElement {
    let tabs = [
        InspectorTab::Inductor,
        InspectorTab::Worker,
        InspectorTab::Chapter,
        InspectorTab::Logs,
    ];
    let mut tab_row = div().flex().items_center().gap(px(4.0));
    for tab in tabs {
        let active = active_tab == tab;
        tab_row = tab_row.child(
            div()
                .id(gpui::SharedString::from(format!("insp-tab-{}", tab.label())))
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(if active {
                    theme::bg_elevated()
                } else {
                    theme::bg_surface()
                })
                .text_size(px(11.0))
                .text_color(if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::SetInspectorTab(tab)))
                .child(tab.label()),
        );
    }
    let tab_bar = div()
        .h(px(38.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between()
        .child(tab_row)
        .child(
            div()
                .id("insp-close")
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::text_muted())
                .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_primary()))
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::CloseInspector))
                .child(icon("x", 13.0)),
        );

    let body: AnyElement = match active_tab {
        InspectorTab::Logs => logs::render(snap, log_filter, dispatch),
        _ => match selected_entity {
            Some(ent) if ent.inspector_tab() == active_tab => ent.render_details(snap, dispatch),
            _ => match active_tab {
                InspectorTab::Inductor => inductor::render(snap, dispatch),
                InspectorTab::Worker => worker::render(None, dispatch),
                InspectorTab::Chapter => chapter::render(snap, None, dispatch),
                InspectorTab::Logs => unreachable!(),
            },
        },
    };

    div()
        .w(px(330.0))
        .h_full()
        .min_h_0()
        .bg(theme::bg_surface())
        .border_l_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(tab_bar)
        .child(
            div()
                .id("inspector-scroll")
                .flex_1()
                .min_h_0()
                .p(px(12.0))
                .overflow_y_scroll()
                .child(body),
        )
        .into_any_element()
}
