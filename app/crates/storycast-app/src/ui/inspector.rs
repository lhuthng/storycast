//! Right object Inspector drawer rendering the selected `Inspectable` entity.

pub mod chapter;
pub mod character;
pub mod conductor;
pub mod worker;

use crate::audio::PlayerSnapshot;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, Inspectable};
use crate::icons::{icon, icon_colored};
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::widgets::empty_state;
use gpui::{div, prelude::*, px, AnyElement};

/// Action emitted by the Worker Priority Chain controls.
#[derive(Debug, Clone)]
pub enum ChainAction {
    MoveUp { worker_id: String, step: String },
    MoveDown { worker_id: String, step: String },
    Toggle { worker_id: String, step: String },
}

pub fn render_inspector(
    snap: &WorkspaceSnapshot,
    selected_entity: Option<&EntityRef>,
    starting_conductor: bool,
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let (hdr_icon, hdr_title) = match selected_entity {
        Some(ent) => (ent.inspector_icon(), ent.inspector_title(snap)),
        None => ("conductor", "Inspector".to_owned()),
    };
    let header = div()
        .h(px(38.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(icon_colored(hdr_icon, 14.0, theme::text_secondary()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(hdr_title),
                ),
        )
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

    let body: AnyElement = match selected_entity {
        Some(ent) => ent.render_details(snap, player, dispatch, starting_conductor),
        None => empty_state("conductor", "Select an item to inspect").into_any_element(),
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
        .child(header)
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
