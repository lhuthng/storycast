//! Workspace settings editing: range bounds and crawl-ahead limit.

use super::*;

use ui::settings::WorkspaceField;

impl StorycastApp {
    pub(crate) fn focus_workspace_field(
        &mut self,
        field: WorkspaceField,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.ws_form.field = Some(field);
        self.modal_focus.focus(window);
        cx.notify();
    }

    pub(crate) fn handle_workspace_settings_key(
        &mut self,
        ev: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        if self.ws_form.field.is_none() {
            return;
        }
        let key = ev.keystroke.key.as_str();
        let accel = ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control;
        if key == "escape" {
            self.ws_form.field = None;
            cx.notify();
            return;
        }
        if key == "enter" {
            self.save_workspace_settings(cx);
            return;
        }
        if key == "tab" {
            self.ws_form.next_field();
            cx.notify();
            return;
        }
        if accel {
            return;
        }
        match key {
            "backspace" | "delete" => {
                if let Some(buf) = self.ws_form.active_mut() {
                    buf.pop();
                }
            }
            _ => {
                if let Some(ch) = &ev.keystroke.key_char {
                    if let Some(buf) = self.ws_form.active_mut() {
                        buf.push_str(ch);
                    }
                }
            }
        }
        self.ws_form.dirty = true;
        cx.notify();
    }

    fn workspace_settings_patch(&self) -> Result<serde_json::Value, String> {
        let bound = |text: &str, label: &str| -> Result<serde_json::Value, String> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(serde_json::Value::Null);
            }
            if let Ok(n) = text.parse::<u64>() {
                if n < 1 {
                    return Err(format!("{label} must be at least 1."));
                }
                return Ok(serde_json::json!(n));
            }
            Ok(serde_json::json!(text))
        };
        let first = bound(&self.ws_form.first, "First chapter")?;
        let last = bound(&self.ws_form.last, "Last chapter")?;
        if let (Some(first_no), Some(last_no)) = (first.as_u64(), last.as_u64()) {
            if first_no > last_no {
                return Err("First chapter must not come after Last chapter.".to_owned());
            }
        }
        let ahead_text = self.ws_form.max_ahead.trim();
        let ahead = if ahead_text.is_empty() {
            serde_json::Value::Null
        } else {
            let n = ahead_text
                .parse::<u64>()
                .map_err(|_| "Crawl ahead limit must be a whole number.".to_owned())?;
            serde_json::json!(n)
        };
        Ok(serde_json::json!({
            "range.first": first,
            "range.last": last,
            "crawl.max_ahead": ahead,
        }))
    }

    pub(crate) fn save_workspace_settings(&mut self, cx: &mut Context<Self>) {
        let patch = match self.workspace_settings_patch() {
            Ok(patch) => patch,
            Err(msg) => {
                self.set_status(StatusTone::Error, msg);
                cx.notify();
                return;
            }
        };
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.patch_settings(&patch).await {
                Ok(settings) => {
                    let _ = tx.send(UiUpdate::SettingsSaved(settings));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Save settings failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }
}
