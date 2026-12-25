//! Packs view placeholder for M4 (full R2 discovery & preview lands in M5).

use crate::theme;
use crate::ui::widgets::{badge, chip, empty_state, panel_card, section_title};
use bm_protocol::CatalogEntry;
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_packs(registry_url: &str, packs: &[CatalogEntry]) -> AnyElement {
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
                        .child("Packs"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(registry_url.to_owned()),
                ),
        )
        .child(badge("Read-only v1", theme::status_ok()));

    let body: AnyElement = if packs.is_empty() {
        empty_state(
            "No local packs scanned yet",
            "Attach a workspace Inductor to list Store packs, or wait for M5 live R2 catalog browse.",
        )
        .into_any_element()
    } else {
        let mut grid = div().flex().flex_wrap().gap(px(10.0));
        for entry in packs {
            grid = grid.child(
                panel_card()
                    .w(px(240.0))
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
                                    .text_size(px(13.0))
                                    .text_color(theme::text_primary())
                                    .child(entry.name.clone()),
                            )
                            .child(chip(format!("{:?}", entry.kind))),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_secondary())
                            .child(format!("{} items · v{}", entry.item_count, entry.version)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_title("INSTALLED PACKS"))
            .child(grid)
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
