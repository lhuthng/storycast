//! Structured Packs browser: grouped by kind (Voices, Sound Packs, Adapters, Engines, Scripts)
//! with a review detail pane listing every element/file inside the selected pack.

use std::collections::HashMap;

use crate::audio::PlayerSnapshot;
use crate::client::{PackDetail, PackFileItem};
use crate::dispatch::{AppAction, Dispatch};
use crate::icons::icon_colored;
use crate::launcher::format_bytes;
use crate::state::PackSource;
use crate::theme;
use crate::ui::widgets::{badge, chip, empty_state, panel_card, section_title, status_dot};
use bm_protocol::{CatalogEntry, PackKind};
use gpui::{div, prelude::*, px, AnyElement, SharedString};

mod detail;
use detail::render_pack_detail_pane;

const KIND_ORDER: [PackKind; 5] = [
    PackKind::Voices,
    PackKind::Packs,
    PackKind::Adapters,
    PackKind::Engines,
    PackKind::Scripts,
];

fn kind_label(kind: PackKind) -> &'static str {
    match kind {
        PackKind::Voices => "Voices",
        PackKind::Packs => "Sound Packs",
        PackKind::Adapters => "Adapters",
        PackKind::Engines => "Instruments",
        PackKind::Scripts => "Scripts",
    }
}

fn kind_color(kind: PackKind) -> gpui::Rgba {
    match kind {
        PackKind::Voices => theme::accent(),
        PackKind::Packs => theme::status_ok(),
        PackKind::Adapters => theme::status_warn(),
        PackKind::Engines => gpui::rgb(0xc084fc),
        PackKind::Scripts => gpui::rgb(0x38bdf8),
    }
}

pub fn is_pack_audio_file(path: &str) -> bool {
    path.starts_with("clips/")
        || path.starts_with("assets/files/")
        || path.ends_with(".wav")
        || path.ends_with(".mp3")
        || path.ends_with(".ogg")
        || path.ends_with(".flac")
}

#[allow(clippy::too_many_arguments)]
pub fn render_packs(
    registry_url: &str,
    source: PackSource,
    kind_filter: Option<PackKind>,
    local_packs: &[CatalogEntry],
    live_packs: &[CatalogEntry],
    selected: Option<&(PackKind, String)>,
    selected_key: Option<&str>,
    detail: Option<&PackDetail>,
    detail_loading: bool,
    conductor_online: bool,
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let active_list = match source {
        PackSource::Local => local_packs,
        PackSource::LiveR2 => live_packs,
    };

    // Index local packs so Live R2 rows can show Installed / Update / Remote badges.
    let local_map: HashMap<(PackKind, &str), &CatalogEntry> = local_packs
        .iter()
        .map(|p| ((p.kind, p.id.as_str()), p))
        .collect();

    let src_pill = |id: &'static str, label: &'static str, target: PackSource| {
        let active = source == target;
        let d = dispatch.clone();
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
            .on_click(move |_, _, app| d.emit(AppAction::SetPackSource(target), app))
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
                        .font_weight(gpui::FontWeight::SEMIBOLD)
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
                .child(src_pill("packs-src-local", "Store", PackSource::Local))
                .child(src_pill("packs-src-live", "Live R2", PackSource::LiveR2))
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
                        .on_click(dispatch.on_click(AppAction::FetchLivePacks))
                        .child(icon_colored("refresh", 13.0, theme::text_primary())),
                ),
        );

    // Kind filter bar with live counts.
    let mut filter_bar = div().flex().items_center().flex_wrap().gap(px(6.0));
    filter_bar = filter_bar.child(kind_filter_pill(
        "packs-kind-all",
        format!("All ({})", active_list.len()),
        None,
        kind_filter.is_none(),
        theme::accent(),
        dispatch,
    ));
    for kind in KIND_ORDER {
        let count = active_list.iter().filter(|p| p.kind == kind).count();
        if count == 0 {
            continue;
        }
        filter_bar = filter_bar.child(kind_filter_pill(
            SharedString::from(format!("packs-kind-{}", kind.as_str())),
            format!("{} ({count})", kind_label(kind)),
            Some(kind),
            kind_filter == Some(kind),
            kind_color(kind),
            dispatch,
        ));
    }

    let body: AnyElement = if active_list.is_empty() {
        let title = match source {
            PackSource::Local => "No local packs in store",
            PackSource::LiveR2 => "Loading R2 catalog…",
        };
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(empty_state("package", title))
            .into_any_element()
    } else {
        // Left pane: packs cleanly grouped by PackKind.
        let mut left_col = div()
            .id("packs-list-scroll")
            .w(px(360.0))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .pr(px(4.0))
            .flex()
            .flex_col()
            .gap(px(12.0));

        for kind in KIND_ORDER {
            if kind_filter.is_some() && kind_filter != Some(kind) {
                continue;
            }
            let mut group_items: Vec<&CatalogEntry> =
                active_list.iter().filter(|p| p.kind == kind).collect();
            if group_items.is_empty() {
                continue;
            }
            group_items.sort_by(|a, b| a.name.cmp(&b.name));

            let mut rows = div().flex().flex_col().gap(px(5.0));
            for entry in &group_items {
                let is_selected =
                    selected.is_some_and(|(k, id)| *k == entry.kind && id == &entry.id);
                let install_badge = if source == PackSource::LiveR2 {
                    match local_map.get(&(entry.kind, entry.id.as_str())) {
                        Some(loc) if loc.manifest_hash == entry.manifest_hash || loc.version == entry.version => {
                            Some(("Installed", theme::status_ok()))
                        }
                        Some(_) => Some(("Update", theme::status_warn())),
                        None => Some(("Remote", theme::text_muted())),
                    }
                } else {
                    None
                };
                rows = rows.child(render_pack_row(entry, is_selected, install_badge, dispatch));
            }

            left_col = left_col.child(
                div()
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
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(status_dot(kind_color(kind)))
                                    .child(section_title(kind_label(kind).to_uppercase())),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme::text_muted())
                                    .child(format!("{}", group_items.len())),
                            ),
                    )
                    .child(rows),
            );
        }

        // Right pane: selected pack review + full element/file list.
        let selected_entry = selected.and_then(|(k, id)| {
            active_list
                .iter()
                .find(|p| p.kind == *k && p.id == *id)
        });
        let right_pane = render_pack_detail_pane(
            source,
            selected_entry,
            selected_key,
            selected_entry
                .and_then(|e| local_map.get(&(e.kind, e.id.as_str())).copied()),
            detail,
            detail_loading,
            conductor_online,
            player,
            dispatch,
        );

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .gap(px(14.0))
            .child(left_col)
            .child(right_pane)
            .into_any_element()
    };

    div()
        .flex_1()
        .h_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header)
        .child(filter_bar)
        .child(body)
        .into_any_element()
}

fn kind_filter_pill(
    id: impl Into<SharedString>,
    label: String,
    target: Option<PackKind>,
    active: bool,
    tint: gpui::Rgba,
    dispatch: &Dispatch,
) -> AnyElement {
    let d = dispatch.clone();
    div()
        .id(id.into())
        .px(px(9.0))
        .py(px(3.5))
        .rounded(px(999.0))
        .bg(if active {
            theme::bg_elevated()
        } else {
            theme::bg_surface()
        })
        .border_1()
        .border_color(if active { tint } else { theme::border() })
        .hover(|s| s.bg(theme::bg_hover()))
        .text_size(px(10.5))
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(if active {
            theme::text_primary()
        } else {
            theme::text_muted()
        })
        .cursor_pointer()
        .on_click(move |_, _, app| d.emit(AppAction::SetPackKindFilter(target), app))
        .child(label)
        .into_any_element()
}

fn render_pack_row(
    entry: &CatalogEntry,
    selected: bool,
    status_badge: Option<(&'static str, gpui::Rgba)>,
    dispatch: &Dispatch,
) -> AnyElement {
    let d = dispatch.clone();
    let kind = entry.kind;
    let id = entry.id.clone();
    let version = entry.version.clone();

    let mut top = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::text_primary())
                .child(entry.name.clone()),
        );
    if let Some((lbl, col)) = status_badge {
        top = top.child(badge(lbl, col));
    }

    let mut meta = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(10.0))
        .text_color(theme::text_muted())
        .child(format!(
            "{} items · v{} · {}",
            entry.item_count,
            entry.version,
            format_bytes(entry.total_bytes)
        ));
    if let Some(lang) = &entry.language {
        meta = meta.child(chip(lang.clone()));
    }

    div()
        .id(SharedString::from(format!(
            "pack-row-{}-{}",
            entry.kind.as_str(),
            entry.id
        )))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(if selected {
            theme::bg_elevated()
        } else {
            theme::bg_surface()
        })
        .border_1()
        .border_color(if selected {
            kind_color(entry.kind)
        } else {
            theme::border()
        })
        .hover(|s| s.bg(theme::bg_hover()))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .cursor_pointer()
        .on_click(move |_, _, app| {
            d.emit(
                AppAction::SelectPack {
                    kind,
                    id: id.clone(),
                    version: version.clone(),
                },
                app,
            );
        })
        .child(top)
        .child(meta)
        .into_any_element()
}

