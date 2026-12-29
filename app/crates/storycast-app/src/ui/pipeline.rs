//! Virtualized hierarchical Chapters view with cached flattened rows (scales to 1500+ chapters).

use crate::client::ChapterSummary;
use crate::dispatch::{AppAction, Dispatch};
use crate::entity::{EntityRef, Tone};
use crate::icons::icon_colored;
use crate::state::WorkspaceSnapshot;
use crate::theme;
use crate::ui::modal::ConfirmModalSpec;
use crate::ui::widgets::{action_btn, empty_state, status_dot};
use gpui::{div, prelude::*, px, uniform_list, AnyElement, MouseButton, Rgba};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone)]
pub enum FlatRow {
    Group {
        name: String,
        collapsed: bool,
        done: usize,
        total: usize,
        active: bool,
        failed: bool,
    },
    Chapter {
        chapter: Box<ChapterSummary>,
        status: (String, Rgba),
    },
}

/// Cached flattened row projection so 1500+ chapters are not cloned on every render pass.
#[derive(Default)]
pub struct PipelineRowCache {
    version: u64,
    failed_only: bool,
    collapsed_groups: BTreeSet<String>,
    has_groups: bool,
    done_count: usize,
    failed_count: usize,
    rows: Arc<Vec<FlatRow>>,
}

impl PipelineRowCache {
    pub fn get_or_rebuild(
        &mut self,
        snap: &WorkspaceSnapshot,
        collapsed_groups: &BTreeSet<String>,
        failed_only: bool,
    ) -> (Arc<Vec<FlatRow>>, bool, usize, usize) {
        if self.version == snap.chapters_version
            && self.failed_only == failed_only
            && self.collapsed_groups == *collapsed_groups
            && !(snap.chapters.is_empty() && !self.rows.is_empty())
        {
            return (
                Arc::clone(&self.rows),
                self.has_groups,
                self.done_count,
                self.failed_count,
            );
        }

        let failed_count = snap
            .chapters
            .iter()
            .filter(|c| snap.chapter_is_failed(c))
            .count();
        let done_count = snap
            .chapters
            .iter()
            .filter(|c| c.mixed && !snap.chapter_is_failed(c))
            .count();

        let filtered: Vec<&ChapterSummary> = if failed_only {
            snap.chapters
                .iter()
                .filter(|ch| snap.chapter_is_failed(ch))
                .collect()
        } else {
            snap.chapters.iter().collect()
        };

        let has_groups = filtered.iter().any(|c| c.group.is_some());
        let mut flat_rows: Vec<FlatRow> = Vec::with_capacity(filtered.len() + 16);
        if has_groups {
            let mut order: Vec<String> = Vec::new();
            let mut buckets: BTreeMap<String, Vec<&ChapterSummary>> = BTreeMap::new();
            for ch in filtered {
                let key = ch
                    .group
                    .clone()
                    .unwrap_or_else(|| "Chapters".to_owned());
                if !buckets.contains_key(&key) {
                    order.push(key.clone());
                }
                buckets.entry(key).or_default().push(ch);
            }
            for name in order {
                let Some(list) = buckets.remove(&name) else {
                    continue;
                };
                let g_total = list.len();
                let g_done = list
                    .iter()
                    .filter(|c| c.mixed && !snap.chapter_is_failed(c))
                    .count();
                let g_active = list
                    .iter()
                    .any(|c| snap.chapter_active_stage.contains_key(&c.ordinal));
                let g_failed = list.iter().any(|c| snap.chapter_is_failed(c));
                let collapsed = !failed_only && collapsed_groups.contains(&name);
                flat_rows.push(FlatRow::Group {
                    name: name.clone(),
                    collapsed,
                    done: g_done,
                    total: g_total,
                    active: g_active,
                    failed: g_failed,
                });
                if !collapsed {
                    for ch in list {
                        let status = snap.chapter_status(ch);
                        flat_rows.push(FlatRow::Chapter {
                            chapter: Box::new(ch.clone()),
                            status,
                        });
                    }
                }
            }
        } else {
            for ch in filtered {
                let status = snap.chapter_status(ch);
                flat_rows.push(FlatRow::Chapter {
                    chapter: Box::new(ch.clone()),
                    status,
                });
            }
        }

        self.version = snap.chapters_version;
        self.failed_only = failed_only;
        self.collapsed_groups = collapsed_groups.clone();
        self.has_groups = has_groups;
        self.done_count = done_count;
        self.failed_count = failed_count;
        self.rows = Arc::new(flat_rows);
        (Arc::clone(&self.rows), has_groups, done_count, failed_count)
    }
}

pub fn render_pipeline(
    snap: &WorkspaceSnapshot,
    cache: &mut PipelineRowCache,
    selected_chapter_ordinal: Option<usize>,
    collapsed_groups: &BTreeSet<String>,
    failed_only: bool,
    dispatch: &Dispatch,
) -> AnyElement {
    let total = snap.chapters.len();
    let (flat_rows, has_groups, done_count, failed_count) =
        cache.get_or_rebuild(snap, collapsed_groups, failed_only);

    let mut filter_row = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .id("pipe-failed-filter")
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(5.0))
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
                    theme::text_secondary()
                })
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::ToggleFailedOnly))
                .child(format!("Failed ({failed_count})")),
        );
    if failed_count > 0 {
        filter_row = filter_row.child(action_btn(
            "pipe-retry-all",
            "refresh",
            "Retry All",
            Tone::Warn,
            dispatch,
            AppAction::RequestConfirm(Box::new(ConfirmModalSpec {
                title: "Retry all failed chapters?".to_owned(),
                message: format!(
                    "Clear unresolved failure records on {failed_count} chapter(s) and queue them to re-run."
                ),
                detail: None,
                confirm_label: "Retry All".to_owned(),
                tone: Tone::Warn,
                action: Box::new(AppAction::RetryAllFailed),
            })),
        ));
    }

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .pb(px(12.0))
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child("Chapters"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(format!("{done_count}/{total}")),
                ),
        )
        .child(filter_row);

    let d_list = dispatch.clone();
    let body: AnyElement = if flat_rows.is_empty() {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(empty_state(
                "activity",
                if failed_only {
                    "No failed chapters"
                } else {
                    "No chapters"
                },
            ))
            .into_any_element()
    } else {
        let count = flat_rows.len();
        uniform_list("pipeline-list", count, move |range, _window, _cx| {
            range
                .map(|ix| match &flat_rows[ix] {
                    FlatRow::Group {
                        name,
                        collapsed,
                        done,
                        total,
                        active,
                        failed,
                    } => {
                        let pct = if *total > 0 {
                            (*done as f32 / *total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let dot_col = if *active {
                            theme::status_warn()
                        } else if *failed {
                            theme::status_err()
                        } else if *done == *total && *total > 0 {
                            theme::status_ok()
                        } else {
                            theme::text_muted()
                        };
                        div()
                            .id(gpui::SharedString::from(format!("grp-{ix}")))
                            .h(px(36.0))
                            .w_full()
                            .px(px(8.0))
                            .bg(theme::bg_surface())
                            .border_b_1()
                            .border_color(theme::border())
                            .hover(|s| s.bg(theme::bg_elevated()))
                            .cursor_pointer()
                            .on_click(d_list.on_click(AppAction::ToggleChapterGroup(name.clone())))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(icon_colored(
                                        if *collapsed {
                                            "chevron-right"
                                        } else {
                                            "chevron-down"
                                        },
                                        13.0,
                                        theme::text_muted(),
                                    ))
                                    .child(status_dot(dot_col))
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
                                            .child(name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(64.0))
                                            .h(px(4.0))
                                            .rounded_full()
                                            .bg(theme::border_strong())
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(px(pct * 64.0))
                                                    .rounded_full()
                                                    .bg(dot_col),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(42.0))
                                            .text_right()
                                            .text_size(px(10.0))
                                            .text_color(theme::text_muted())
                                            .child(format!("{done}/{total}")),
                                    ),
                            )
                    }
                    FlatRow::Chapter { chapter: ch, status } => {
                        let ord = ch.ordinal;
                        let selected = selected_chapter_ordinal == Some(ord);
                        let title = if ch.title.is_empty() {
                            "Untitled".to_owned()
                        } else {
                            ch.title.clone()
                        };
                        let state_pill = if status.0 == "Pending" {
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .child(status_dot(theme::border_strong()))
                                .into_any_element()
                        } else {
                            state_chip(status.0.clone(), status.1)
                        };
                        let d_ctx = d_list.clone();
                        div()
                            .id(gpui::SharedString::from(format!("pipe-ch-{ord}")))
                            .h(px(36.0))
                            .w_full()
                            .pl(if has_groups { px(26.0) } else { px(8.0) })
                            .pr(px(8.0))
                            .border_b_1()
                            .border_color(theme::border())
                            .bg(if selected {
                                theme::bg_elevated()
                            } else {
                                theme::bg_base()
                            })
                            .hover(|s| s.bg(theme::bg_surface()))
                            .cursor_pointer()
                            .on_click(d_list.on_click(AppAction::Inspect(EntityRef::Chapter(ord))))
                            .on_mouse_down(MouseButton::Right, move |ev, _, app| {
                                d_ctx.emit(
                                    AppAction::OpenContextMenu {
                                        target: EntityRef::Chapter(ord),
                                        pos: ev.position,
                                    },
                                    app,
                                );
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .w(px(36.0))
                                            .flex_shrink_0()
                                            .text_size(px(11.0))
                                            .text_color(theme::text_muted())
                                            .child(format!("#{ord}")),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(12.0))
                                            .text_color(theme::text_primary())
                                            .child(title),
                                    ),
                            )
                            .child(state_pill)
                    }
                })
                .collect()
        })
        .flex_1()
        .min_h_0()
        .w_full()
        .into_any_element()
    };

    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .px(px(20.0))
        .pt(px(16.0))
        .pb(px(12.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(header)
        .child(body)
        .into_any_element()
}

fn state_chip(label: impl Into<gpui::SharedString>, color: Rgba) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme::bg_surface())
        .border_1()
        .border_color(color)
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(status_dot(color))
        .child(div().text_size(px(10.0)).text_color(color).child(label.into()))
        .into_any_element()
}
