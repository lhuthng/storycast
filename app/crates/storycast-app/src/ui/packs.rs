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
        PackKind::Engines => "Engines",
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

#[allow(clippy::too_many_arguments)]
fn render_pack_detail_pane(
    source: PackSource,
    entry: Option<&CatalogEntry>,
    selected_key: Option<&str>,
    local_match: Option<&CatalogEntry>,
    detail: Option<&PackDetail>,
    loading: bool,
    conductor_online: bool,
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let Some(entry) = entry else {
        return panel_card()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(empty_state(
                "package",
                "Select a pack on the left to review its metadata and elements",
            ))
            .into_any_element();
    };

    let tint = kind_color(entry.kind);
    let mut head_right = div().flex().items_center().gap(px(6.0));
    head_right = head_right.child(badge(kind_label(entry.kind), tint));
    if source == PackSource::LiveR2 && conductor_online {
        let needs_install = local_match
            .is_none_or(|loc| loc.manifest_hash != entry.manifest_hash && loc.version != entry.version);
        let btn_label = if local_match.is_none() {
            "Install"
        } else if needs_install {
            "Update"
        } else {
            "Reinstall"
        };
        let d_inst = dispatch.clone();
        let kind = entry.kind;
        let id = entry.id.clone();
        head_right = head_right.child(
            div()
                .id(SharedString::from(format!("pack-install-{}-{}", kind.as_str(), id)))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(if needs_install {
                    theme::accent()
                } else {
                    theme::bg_elevated()
                })
                .border_1()
                .border_color(if needs_install {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .hover(|s| s.opacity(0.9))
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if needs_install {
                    theme::bg_base()
                } else {
                    theme::text_primary()
                })
                .cursor_pointer()
                .on_click(move |_, _, app| {
                    d_inst.emit(
                        AppAction::PreflightInstallPack {
                            kind,
                            id: id.clone(),
                        },
                        app,
                    );
                })
                .child(btn_label),
        );
    }

    let mut meta_line = format!(
        "v{} · {} items · {}",
        entry.version,
        entry.item_count,
        format_bytes(entry.total_bytes)
    );
    if !entry.updated_at.is_empty() {
        meta_line.push_str(&format!(" · updated {}", entry.updated_at));
    }

    let mut summary_card = panel_card()
        .p(px(14.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(entry.name.clone()),
                )
                .child(head_right),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(meta_line),
        );

    if entry.language.is_some() || !entry.tags.is_empty() {
        let mut tags_row = div().flex().items_center().flex_wrap().gap(px(4.0));
        if let Some(lang) = &entry.language {
            tags_row = tags_row.child(badge(lang.clone(), theme::accent()));
        }
        for tag in &entry.tags {
            tags_row = tags_row.child(chip(format!("#{tag}")));
        }
        summary_card = summary_card.child(tags_row);
    }

    // Elements / files section grouped cleanly by sub-type (Lua scripts, audio assets, models, other).
    let elements_body: AnyElement = if loading {
        div()
            .p(px(16.0))
            .text_size(px(11.0))
            .text_color(theme::text_muted())
            .child("Loading pack elements…")
            .into_any_element()
    } else if let Some(d) = detail {
        if d.files.is_empty() {
            div()
                .p(px(16.0))
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("No files listed in this pack.")
                .into_any_element()
        } else {
            render_pack_elements(
                selected_key.unwrap_or(""),
                &d.files,
                player,
                dispatch,
            )
        }
    } else {
        div()
            .p(px(16.0))
            .text_size(px(11.0))
            .text_color(theme::text_muted())
            .child("Elements unavailable.")
            .into_any_element()
    };

    div()
        .id("pack-detail-scroll")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(summary_card)
        .child(
            panel_card()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(section_title(format!(
                    "ELEMENTS & FILES ({})",
                    detail.map_or(0, |d| d.files.len())
                )))
                .child(elements_body),
        )
        .into_any_element()
}

fn render_pack_elements(
    pack_key: &str,
    files: &[PackFileItem],
    player: &PlayerSnapshot,
    dispatch: &Dispatch,
) -> AnyElement {
    let mut lua_files = Vec::new();
    let mut audio_files = Vec::new();
    let mut model_files = Vec::new();
    let mut other_files = Vec::new();

    for f in files {
        if f.path.ends_with(".lua") {
            lua_files.push(f);
        } else if is_pack_audio_file(&f.path) {
            audio_files.push(f);
        } else if f.path.starts_with("models/")
            || f.path.ends_with(".onnx")
            || f.path.ends_with(".safetensors")
            || f.path.ends_with(".bin")
        {
            model_files.push(f);
        } else {
            other_files.push(f);
        }
    }

    audio_files.sort_by(|a, b| {
        let rank = |m: Option<&str>| match m {
            Some("music") => 0,
            Some("bed") => 1,
            Some("hit") => 2,
            Some("voice") => 3,
            _ => 4,
        };
        rank(a.mode.as_deref())
            .cmp(&rank(b.mode.as_deref()))
            .then_with(|| {
                let la = a.display_name.as_deref().unwrap_or(&a.path);
                let lb = b.display_name.as_deref().unwrap_or(&b.path);
                la.cmp(lb)
            })
    });

    let mut groups = div().flex().flex_col().gap(px(10.0));
    for (title, tint, items, is_audio) in [
        ("LUA SCRIPTS & MANIFESTS", gpui::rgb(0x38bdf8), lua_files, false),
        ("AUDIO CLIPS & ASSETS", theme::status_ok(), audio_files, true),
        ("MODEL WEIGHTS", gpui::rgb(0xc084fc), model_files, false),
        ("OTHER FILES", theme::text_muted(), other_files, false),
    ] {
        if items.is_empty() {
            continue;
        }
        let mut list = div().flex().flex_col().gap(px(4.0));
        for (idx, item) in items.iter().enumerate() {
            let track_key = format!("pack:{pack_key}:{}", item.path);
            let is_active = player.active_key.as_deref() == Some(track_key.as_str());
            let is_playing = is_active && player.playing;
            let is_loading = is_active && player.loading;

            let label = item
                .display_name
                .clone()
                .unwrap_or_else(|| item.path.clone());

            let mut right = div().flex().items_center().gap(px(6.0)).flex_shrink_0();
            if let Some(mode) = &item.mode {
                let mode_col = match mode.as_str() {
                    "music" => theme::accent(),
                    "bed" => theme::status_ok(),
                    "hit" => theme::status_warn(),
                    _ => theme::text_secondary(),
                };
                right = right.child(badge(mode.clone(), mode_col));
            }
            if let Some(pt) = &item.point {
                right = right.child(badge(pt.clone(), theme::accent()));
            }
            if let Some(dur) = item.duration {
                let secs = dur.round() as u64;
                right = right.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(format!("{:02}:{:02}", secs / 60, secs % 60)),
                );
            }
            right = right.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme::text_muted())
                    .child(format_bytes(item.size)),
            );

            let mut left = div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.0));
            if is_audio && (item.local_path.is_some() || item.remote_url.is_some()) {
                let pk = pack_key.to_owned();
                let fp = item.path.clone();
                let d_play = dispatch.clone();
                let play_icon = if is_playing { "pause" } else { "play" };
                left = left.child(
                    div()
                        .id(SharedString::from(format!("pack-play-{idx}")))
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(if is_loading {
                            theme::status_warn()
                        } else if is_active {
                            theme::accent()
                        } else {
                            theme::bg_surface()
                        })
                        .border_1()
                        .border_color(if is_active {
                            theme::accent()
                        } else {
                            theme::border_strong()
                        })
                        .hover(|s| s.border_color(theme::accent()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(move |_, _, app| {
                            d_play.emit(
                                AppAction::PlayPackAudio {
                                    pack_key: pk.clone(),
                                    file_path: fp.clone(),
                                },
                                app,
                            );
                        })
                        .child(icon_colored(
                            play_icon,
                            9.5,
                            if is_active {
                                theme::bg_base()
                            } else {
                                theme::text_primary()
                            },
                        )),
                );
            } else {
                left = left.child(status_dot(tint));
            }

            let mut text_col = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(10.5))
                        .font_weight(if is_active || item.display_name.is_some() {
                            gpui::FontWeight::MEDIUM
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(theme::text_primary())
                        .child(label),
                );
            if let Some(sum) = &item.summary {
                text_col = text_col.child(
                    div()
                        .text_size(px(9.5))
                        .text_color(theme::text_muted())
                        .child(sum.clone()),
                );
            } else if !item.tags.is_empty() {
                let mut tag_row = div().flex().items_center().flex_wrap().gap(px(3.0));
                for t in item.tags.iter().take(5) {
                    tag_row = tag_row.child(chip(format!("#{t}")));
                }
                text_col = text_col.child(tag_row);
            }
            left = left.child(text_col);

            let mut row = div()
                .id(SharedString::from(format!("pack-el-{title}-{idx}")))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(if is_active {
                    theme::accent()
                } else {
                    theme::border()
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(left)
                .child(right);

            if let Some(local_p) = &item.local_path {
                if item.path.ends_with(".lua") {
                    let p = local_p.clone();
                    let d = dispatch.clone();
                    row = row
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::bg_hover()).border_color(theme::accent()))
                        .on_click(move |_, _, app| {
                            d.emit(AppAction::OpenFileInEditor(p.clone()), app);
                        });
                }
            }
            list = list.child(row);
        }

        groups = groups.child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(format!("{title} ({})", items.len())),
                )
                .child(list),
        );
    }

    groups.into_any_element()
}
