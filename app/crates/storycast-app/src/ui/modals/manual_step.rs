//! Manual Prompt / Paste Answer modal for model steps (`digest.*`).

use crate::dispatch::{AppAction, Dispatch};
use crate::entity::Tone;
use crate::icons::icon_colored;
use crate::state::ManualStepModal;
use crate::theme;
use crate::ui::modal::modal_shell;
use crate::ui::widgets::{action_btn, chip, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement, FontWeight, SharedString};

fn looks_like_json(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
        return true;
    }
    // Check for fenced or embedded JSON object/array (mirrors backend `decode_content`).
    let has_open = trimmed.contains('{') || trimmed.contains('[');
    let has_close = trimmed.contains('}') || trimmed.contains(']');
    has_open && has_close
}

fn preview_snippet(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let head: String = text.chars().take(max_chars).collect();
    format!("{head}\n… ({} more chars)", count - max_chars)
}

pub fn render_manual_step_modal(modal: &ManualStepModal, dispatch: &Dispatch) -> AnyElement {
    let mut body = div().flex().flex_col().gap(px(12.0));

    if modal.loading {
        body = body.child(
            div()
                .py(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(format!(
                    "Rendering prompt for #{} · {}…",
                    modal.ordinal, modal.step
                )),
        );
    } else if let Some(prompt) = &modal.prompt {
        // Part-job selector (`digest.attribution`, `digest.staging`).
        if prompt.part_job && !prompt.parts.is_empty() {
            let mut row = div().flex().flex_wrap().items_center().gap(px(5.0));
            for p in &prompt.parts {
                let selected = prompt.selected_part == Some(p.index);
                let dot_color = match p.status.as_str() {
                    "done" => theme::status_ok(),
                    "failed" => theme::status_err(),
                    "pending" => theme::status_warn(),
                    _ => theme::text_muted(),
                };
                row = row.child(
                    div()
                        .id(SharedString::from(format!("manual-part-{}", p.index)))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(if selected {
                            theme::bg_elevated()
                        } else {
                            theme::bg_base()
                        })
                        .border_1()
                        .border_color(if selected {
                            theme::accent()
                        } else {
                            theme::border()
                        })
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ManualStepSelectPart(p.index)))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().size(px(6.0)).rounded_full().bg(dot_color))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(theme::text_primary())
                                .child(format!("Part {} ({})", p.index, p.status)),
                        ),
                );
            }
            body = body
                .child(section_title("CHAPTER PARTS"))
                .child(row);
        }

        // Chunking mode toggle for chunked chapter steps (`digest.repair`, `digest.translate`).
        if prompt.can_combine_single {
            let mut mode_row = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(6.0))
                .bg(theme::bg_base())
                .border_1()
                .border_color(theme::border())
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_secondary())
                        .child(format!(
                            "Chunking: auto-split produces {} chunks; web chat models can usually handle 1 combined chunk.",
                            prompt.default_chunks
                        )),
                );
            let toggle = div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .id("manual-chunk-auto")
                        .px(px(8.0))
                        .py(px(3.5))
                        .rounded(px(4.0))
                        .bg(if !prompt.single_chunk {
                            theme::bg_elevated()
                        } else {
                            theme::bg_surface()
                        })
                        .border_1()
                        .border_color(if !prompt.single_chunk {
                            theme::accent()
                        } else {
                            theme::border()
                        })
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ManualStepToggleSingleChunk(false)))
                        .text_size(px(10.0))
                        .text_color(theme::text_primary())
                        .child(format!("Auto ({})", prompt.default_chunks)),
                )
                .child(
                    div()
                        .id("manual-chunk-single")
                        .px(px(8.0))
                        .py(px(3.5))
                        .rounded(px(4.0))
                        .bg(if prompt.single_chunk {
                            theme::bg_elevated()
                        } else {
                            theme::bg_surface()
                        })
                        .border_1()
                        .border_color(if prompt.single_chunk {
                            theme::accent()
                        } else {
                            theme::border()
                        })
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ManualStepToggleSingleChunk(true)))
                        .text_size(px(10.0))
                        .text_color(theme::text_primary())
                        .child("1 combined chunk"),
                );
            mode_row = mode_row.child(toggle);
            body = body.child(mode_row);
        }

        // Chunk tabs when multiple chunks exist.
        if prompt.chunks.len() > 1 {
            let mut tabs = div().flex().flex_wrap().items_center().gap(px(5.0));
            for (idx, chunk) in prompt.chunks.iter().enumerate() {
                let active = idx == modal.active_chunk;
                let has_ans = modal
                    .answers
                    .get(idx)
                    .is_some_and(|a| !a.trim().is_empty());
                tabs = tabs.child(
                    div()
                        .id(SharedString::from(format!("manual-chunk-tab-{idx}")))
                        .px(px(8.0))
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
                        } else if has_ans {
                            theme::status_ok()
                        } else {
                            theme::border()
                        })
                        .hover(|s| s.bg(theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ManualStepSelectChunk(idx)))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(if has_ans {
                            icon_colored("check", 10.0, theme::status_ok()).into_any_element()
                        } else {
                            div().into_any_element()
                        })
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme::text_primary())
                                .child(format!("Chunk {}/{}", chunk.index, chunk.of)),
                        ),
                );
            }
            body = body.child(tabs);
        }

        if let Some(chunk) = prompt.chunks.get(modal.active_chunk) {
            // Step 1: Prompt preview + Copy button.
            let mut prompt_header = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(section_title("1. COPY PROMPT TO ANY CHAT MODEL"))
                        .child(chip(format!("{} chars", chunk.combined.chars().count()))),
                )
                .child(action_btn(
                    "manual-copy-prompt",
                    "copy",
                    "Copy Prompt",
                    Tone::Accent,
                    dispatch,
                    AppAction::ManualStepCopyPrompt,
                ));
            if let Some(copied) = &modal.copied_feedback {
                prompt_header = prompt_header.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::status_ok())
                        .child(copied.clone()),
                );
            }
            body = body.child(
                panel_card()
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(prompt_header)
                    .child(
                        div()
                            .id("manual-prompt-scroll")
                            .max_h(px(180.0))
                            .overflow_y_scroll()
                            .p(px(8.0))
                            .rounded(px(5.0))
                            .bg(theme::bg_base())
                            .border_1()
                            .border_color(theme::border())
                            .text_size(px(10.5))
                            .text_color(theme::text_secondary())
                            .child(preview_snippet(&chunk.combined, 2400)),
                    ),
            );

            // Step 2: Paste JSON answer.
            let current_answer = modal
                .answers
                .get(modal.active_chunk)
                .map(String::as_str)
                .unwrap_or("");
            let (status_label, status_color) = if current_answer.trim().is_empty() {
                ("Empty", theme::text_muted())
            } else if looks_like_json(current_answer) {
                ("JSON detected", theme::status_ok())
            } else {
                ("Not JSON yet", theme::status_warn())
            };

            let ans_header = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(section_title("2. PASTE MODEL ANSWER (JSON)"))
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(theme::bg_base())
                                .border_1()
                                .border_color(status_color)
                                .text_size(px(9.5))
                                .text_color(status_color)
                                .child(status_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "manual-paste-ans",
                            "clipboard",
                            "Paste (Cmd+V)",
                            Tone::Accent,
                            dispatch,
                            AppAction::ManualStepPasteAnswer,
                        ))
                        .child(action_btn(
                            "manual-clear-ans",
                            "trash-2",
                            "Clear",
                            Tone::Neutral,
                            dispatch,
                            AppAction::ManualStepClearAnswer,
                        )),
                );

            let ans_box = if current_answer.trim().is_empty() {
                div()
                    .p(px(14.0))
                    .rounded(px(5.0))
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(theme::border())
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child("Copy the prompt above, ask any chat model, copy its JSON reply, then press Cmd+V or click Paste.")
                    .into_any_element()
            } else {
                div()
                    .id("manual-answer-scroll")
                    .max_h(px(160.0))
                    .overflow_y_scroll()
                    .p(px(8.0))
                    .rounded(px(5.0))
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(status_color)
                    .text_size(px(10.5))
                    .text_color(theme::text_primary())
                    .child(preview_snippet(current_answer, 2400))
                    .into_any_element()
            };

            body = body.child(
                panel_card()
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(ans_header)
                    .child(ans_box),
            );
        }
    }

    if let Some(err) = &modal.error {
        body = body.child(
            panel_card()
                .p(px(10.0))
                .border_color(theme::status_err())
                .text_size(px(11.0))
                .text_color(theme::status_err())
                .child(err.clone()),
        );
    }

    if let Some(ok) = &modal.success {
        body = body.child(
            panel_card()
                .p(px(10.0))
                .border_color(theme::status_ok())
                .text_size(px(11.0))
                .text_color(theme::status_ok())
                .child(ok.clone()),
        );
    }

    let chunk_count = modal.prompt.as_ref().map_or(0, |p| p.chunks.len());
    let ready_count = modal
        .answers
        .iter()
        .filter(|a| !a.trim().is_empty())
        .count();
    let can_submit = !modal.loading
        && !modal.submitting
        && chunk_count > 0
        && ready_count == chunk_count;

    let submit_label = if modal.submitting {
        "Validating & Submitting…".to_owned()
    } else if chunk_count > 1 {
        format!("Validate & Submit ({ready_count}/{chunk_count} chunks)")
    } else {
        "Validate & Submit".to_owned()
    };

    let footer = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .child("Validated through post hooks, gate hooks, and contract schema before saving."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(action_btn(
                    "manual-close",
                    "x",
                    "Close",
                    Tone::Neutral,
                    dispatch,
                    AppAction::CloseOverlay,
                ))
                .child(if can_submit {
                    action_btn(
                        "manual-submit",
                        "check",
                        submit_label,
                        Tone::Ok,
                        dispatch,
                        AppAction::ManualStepSubmit,
                    )
                    .into_any_element()
                } else {
                    div()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(theme::bg_base())
                        .border_1()
                        .border_color(theme::border())
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(submit_label)
                        .into_any_element()
                }),
        )
        .into_any_element();

    modal_shell(
        "manual-step-modal",
        760.0,
        680.0,
        "clipboard",
        Tone::Accent,
        format!("Manual Run · #{} · {}", modal.ordinal, modal.step),
        Some(SharedString::from(
            "Copy prompt to any external chat model and paste its JSON answer back",
        )),
        body.into_any_element(),
        Some(footer),
        dispatch,
    )
}
