//! Packs browser detail pane: summary/covers/args/limits metadata and file list.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_pack_detail_pane(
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

    if let Some(summary) = entry.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        summary_card = summary_card.child(
            div()
                .text_size(px(11.5))
                .text_color(theme::text_primary())
                .child(summary.to_owned()),
        );
    }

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

    if !entry.covers.is_empty() {
        let mut list = div().flex().flex_col().gap(px(2.0));
        for item in &entry.covers {
            list = list.child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme::text_secondary())
                    .child(format!("• {item}")),
            );
        }
        summary_card = summary_card.child(
            div()
                .pt(px(4.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(section_title("COVERS"))
                .child(list),
        );
    }

    if !entry.args.is_empty() {
        let mut args_row = div().flex().items_center().flex_wrap().gap(px(4.0));
        for arg in &entry.args {
            args_row = args_row.child(chip(arg.clone()));
        }
        summary_card = summary_card.child(
            div()
                .pt(px(4.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(section_title("ARGUMENTS"))
                .child(args_row),
        );
    }

    if let Some(limits) = entry.limits.as_deref().filter(|s| !s.trim().is_empty()) {
        summary_card = summary_card.child(
            div()
                .mt(px(2.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme::bg_base())
                .border_1()
                .border_color(theme::status_warn())
                .text_size(px(10.5))
                .text_color(theme::status_warn())
                .child(format!("Limits: {limits}")),
        );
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
