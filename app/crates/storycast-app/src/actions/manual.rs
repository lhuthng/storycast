//! Manual prompt fetch, clipboard copy/paste, and validated answer submission actions.

use super::*;
use crate::launcher;
use crate::state::ManualStepModal;

impl StorycastApp {
    pub(crate) fn open_manual_step_modal(
        &mut self,
        chapter_id: String,
        ordinal: usize,
        step: String,
        cx: &mut Context<Self>,
    ) {
        self.tooltips.clear();
        self.needs_root_focus = true;
        self.overlay = Some(Overlay::ManualStep(Box::new(ManualStepModal {
            chapter_id,
            ordinal,
            step,
            selected_part: None,
            single_chunk: false,
            active_chunk: 0,
            loading: true,
            submitting: false,
            prompt: None,
            answers: Vec::new(),
            copied_feedback: None,
            error: None,
            success: None,
        })));
        self.reload_manual_prompt(cx);
    }

    pub(crate) fn reload_manual_prompt(&mut self, cx: &mut Context<Self>) {
        self.reload_manual_prompt_inner();
        cx.notify();
    }

    pub(crate) fn reload_manual_prompt_inner(&mut self) {
        let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() else {
            return;
        };
        m.loading = true;
        m.error = None;
        m.copied_feedback = None;
        let chapter_id = m.chapter_id.clone();
        let step = m.step.clone();
        let part = m.selected_part;
        let single_chunk = m.single_chunk;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client
                .manual_prompt(&chapter_id, &step, part, single_chunk)
                .await
            {
                Ok(prompt) => {
                    let _ = tx.send(UiUpdate::ManualPromptLoaded { prompt });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::ManualPromptFailed {
                        msg: format!("{e:#}"),
                    });
                }
            }
        });
        if !started {
            if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
                m.loading = false;
                m.error = Some("Conductor is offline.".to_owned());
            }
        }
    }

    pub(crate) fn manual_step_select_part(&mut self, part: u16, cx: &mut Context<Self>) {
        if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
            m.selected_part = Some(part);
            m.active_chunk = 0;
            m.answers.clear();
            m.success = None;
        }
        self.reload_manual_prompt(cx);
    }

    pub(crate) fn manual_step_toggle_single_chunk(
        &mut self,
        single_chunk: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
            if m.single_chunk == single_chunk {
                return;
            }
            m.single_chunk = single_chunk;
            m.active_chunk = 0;
            m.answers.clear();
            m.success = None;
        }
        self.reload_manual_prompt(cx);
    }

    pub(crate) fn manual_step_select_chunk(&mut self, idx: usize, cx: &mut Context<Self>) {
        if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
            let max = m.prompt.as_ref().map_or(0, |p| p.chunks.len());
            if idx < max {
                m.active_chunk = idx;
                m.copied_feedback = None;
                cx.notify();
            }
        }
    }

    pub(crate) fn manual_step_copy_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() else {
            return;
        };
        let Some(chunk) = m
            .prompt
            .as_ref()
            .and_then(|p| p.chunks.get(m.active_chunk))
        else {
            return;
        };
        match launcher::copy_to_clipboard(&chunk.combined) {
            Ok(()) => {
                m.copied_feedback = Some(format!(
                    "Copied chunk {}/{} ({} chars) to clipboard",
                    chunk.index,
                    chunk.of,
                    chunk.combined.chars().count()
                ));
                m.error = None;
            }
            Err(e) => {
                m.error = Some(format!("Clipboard copy failed: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn manual_step_paste_answer(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
                m.error = Some("Clipboard is empty or does not contain text.".to_owned());
                cx.notify();
            }
            return;
        };
        if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
            let chunk_count = m.prompt.as_ref().map_or(1, |p| p.chunks.len().max(1));
            if m.answers.len() < chunk_count {
                m.answers.resize(chunk_count, String::new());
            }
            if let Some(slot) = m.answers.get_mut(m.active_chunk) {
                *slot = text;
            }
            m.error = None;
            m.success = None;
            cx.notify();
        }
    }

    pub(crate) fn manual_step_clear_answer(&mut self, cx: &mut Context<Self>) {
        if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
            if let Some(slot) = m.answers.get_mut(m.active_chunk) {
                slot.clear();
            }
            m.error = None;
            cx.notify();
        }
    }

    pub(crate) fn manual_step_submit(&mut self, cx: &mut Context<Self>) {
        let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() else {
            return;
        };
        if m.submitting || m.loading {
            return;
        }
        let Some(prompt) = &m.prompt else {
            return;
        };
        if m.answers.len() != prompt.chunks.len()
            || m.answers.iter().any(|a| a.trim().is_empty())
        {
            m.error = Some(format!(
                "Paste an answer for all {} chunk(s) before submitting.",
                prompt.chunks.len()
            ));
            cx.notify();
            return;
        }
        m.submitting = true;
        m.error = None;
        m.success = None;
        let chapter_id = m.chapter_id.clone();
        let step = m.step.clone();
        let part = prompt.selected_part;
        let single_chunk = prompt.single_chunk;
        let answers = m.answers.clone();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client
                .manual_submit(&chapter_id, &step, part, single_chunk, &answers)
                .await
            {
                Ok(resp) => {
                    let _ = tx.send(UiUpdate::ManualSubmitDone { chapter_id, resp });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::ManualSubmitFailed {
                        msg: format!("{e:#}"),
                    });
                }
            }
        });
        if !started {
            if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
                m.submitting = false;
                m.error = Some("Conductor is offline.".to_owned());
            }
        }
        cx.notify();
    }
}
