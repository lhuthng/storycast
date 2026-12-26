//! Packs browser: switch between Local/Workspace Store packs and Live R2 catalog.

use crate::icons::icon_colored;
use crate::launcher::format_bytes;
use crate::state::PackSource;
use crate::theme;
use crate::ui::widgets::{badge, chip, empty_state, panel_card, section_title};
use bm_protocol::CatalogEntry;
use gpui::{div, prelude::*, px, AnyElement};

pub fn render_packs(
    registry_url: &str,
    source: PackSource,
    local_packs: &[CatalogEntry],
    live_packs: &[CatalogEntry],
    on_switch_source: impl Fn(PackSource, &mut gpui::App) + 'static,
    on_refresh_live: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let active_list = match source {
        PackSource::Local => local_packs,
        PackSource::LiveR2 => live_packs,
    };
    let on_src = std::rc::Rc::new(on_switch_source);

    let pill = |id: &'static str, label: &'static str, target: PackSource| {
        let active = source == target;
        let cb = on_src.clone();
        div()
            .id(id)
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(5.0))
            .bg(if active {
                theme::bg_elevated()
            } else {
                theme::bg_base()
            })
            .border_1()
            .border_color(if active {
                theme::accent()
            } else {
                theme::border()
            })
            .text_size(px(11.0))
            .text_color(if active {
                theme::text_primary()
            } else {
                theme::text_muted()
            })
            .cursor_pointer()
            .on_click(move |_, _, app| cb(target, app))
            .child(label)
    };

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
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(pill("packs-src-local", "Store", PackSource::Local))
                .child(pill("packs-src-live", "Live R2", PackSource::LiveR2))
                .child(
                    div()
                        .id("packs-refresh-live")
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .hover(|s| s.bg(theme::bg_hover()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(on_refresh_live)
                        .child(icon_colored("refresh", 13.0, theme::text_primary())),
                ),
        );

    let body: AnyElement = if active_list.is_empty() {
        let title = match source {
            PackSource::Local => "No local packs",
            PackSource::LiveR2 => "Catalog not loaded",
        };
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(empty_state("package", title))
            .into_any_element()
    } else {
        let mut grid = div().flex().flex_wrap().gap(px(10.0));
        for entry in active_list {
            let mut tags = div().flex().flex_wrap().gap(px(4.0));
            if let Some(lang) = &entry.language {
                tags = tags.child(chip(lang.clone()));
            }
            for tag in entry.tags.iter().take(3) {
                tags = tags.child(chip(format!("#{tag}")));
            }
            grid = grid.child(
                panel_card()
                    .w(px(260.0))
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
                            .child(badge(format!("{:?}", entry.kind), theme::accent())),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_secondary())
                            .child(format!(
                                "{} items · v{} · {}",
                                entry.item_count,
                                entry.version,
                                format_bytes(entry.total_bytes)
                            )),
                    )
                    .child(tags),
            );
        }
        div()
            .id("packs-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_title(match source {
                PackSource::Local => "LOCAL / STORE PACKS",
                PackSource::LiveR2 => "REMOTE R2 CATALOG",
            }))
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
