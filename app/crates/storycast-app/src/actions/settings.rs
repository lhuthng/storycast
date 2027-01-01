//! Workspace settings editing and dispatch for Settings sub-tabs.

use super::*;

use crate::ui::settings::{ProviderField, SettingsInput, SettingsTab};

impl StorycastApp {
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
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    let clean = text.replace(['\r', '\n'], "");
                    if let Some(buf) = self.ws_form.active_mut() {
                        buf.push_str(&clean);
                    }
                    self.ws_form.dirty = true;
                    cx.notify();
                }
            }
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

    fn active_settings_buffer_mut(&mut self) -> Option<&mut String> {
        match self.settings_input? {
            SettingsInput::ProviderField => self.provider_form.as_mut()?.active_mut(),
            SettingsInput::ProviderModelQuery => {
                Some(&mut self.provider_form.as_mut()?.model_search.as_mut()?.query)
            }
            SettingsInput::ProviderModelsQuery => {
                Some(&mut self.provider_models.as_mut()?.query)
            }
            SettingsInput::PickerQuery => Some(&mut self.model_picker.as_mut()?.query),
            SettingsInput::PickerManual => Some(&mut self.model_picker.as_mut()?.manual),
            SettingsInput::Stats(field) => Some(self.stats_filters.active_mut(field)),
        }
    }

    fn schedule_settings_search(&mut self) {
        if matches!(
            self.settings_input,
            Some(SettingsInput::ProviderModelQuery)
                | Some(SettingsInput::ProviderModelsQuery)
                | Some(SettingsInput::PickerQuery)
        ) {
            self.settings_search_due = Some(
                std::time::Instant::now() + std::time::Duration::from_millis(300),
            );
        }
    }

    pub(crate) fn poll_settings_search(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(due) = self.settings_search_due else {
            return false;
        };
        if std::time::Instant::now() < due {
            return false;
        }
        self.settings_search_due = None;
        match self.settings_input {
            Some(SettingsInput::ProviderModelQuery)
                if self
                    .provider_form
                    .as_ref()
                    .is_some_and(|form| form.model_search.is_some()) =>
            {
                self.search_provider_form_models(cx);
                true
            }
            Some(SettingsInput::ProviderModelsQuery) if self.provider_models.is_some() => {
                self.search_provider_models_panel(false, cx);
                true
            }
            Some(SettingsInput::PickerQuery) if self.model_picker.is_some() => {
                self.search_model_picker(false, cx);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn handle_settings_key(
        &mut self,
        ev: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        if self.ws_form.field.is_some() {
            self.handle_workspace_settings_key(ev, cx);
            return;
        }
        if self.settings_input.is_none() {
            return;
        }
        let key = ev.keystroke.key.as_str();
        let accel = ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control;
        if key == "escape" {
            self.settings_search_due = None;
            self.settings_input = None;
            if let Some(form) = self.provider_form.as_mut() {
                form.field = None;
            }
            cx.notify();
            return;
        }
        if key == "enter" {
            self.settings_search_due = None;
            match self.settings_input {
                Some(SettingsInput::ProviderField) => {
                    self.settings_input = None;
                    self.save_provider_form(cx);
                }
                Some(SettingsInput::ProviderModelQuery) => {
                    self.search_provider_form_models(cx);
                }
                Some(SettingsInput::ProviderModelsQuery) => {
                    self.refresh_provider_models(cx);
                }
                Some(SettingsInput::PickerQuery) => {
                    self.search_model_picker(false, cx);
                }
                Some(SettingsInput::PickerManual) => {
                    self.settings_input = None;
                    self.pick_manual_model();
                    cx.notify();
                }
                Some(SettingsInput::Stats(_)) => {
                    self.settings_input = None;
                    self.refresh_stats(cx);
                }
                None => {}
            }
            return;
        }
        if key == "tab" {
            if matches!(self.settings_input, Some(SettingsInput::ProviderField)) {
                if let Some(form) = self.provider_form.as_mut() {
                    let next = match form.field {
                        Some(ProviderField::Id) | None => ProviderField::BaseUrl,
                        Some(ProviderField::BaseUrl) => ProviderField::ApiKey,
                        Some(ProviderField::ApiKey) => ProviderField::ApiKeyEnv,
                        Some(ProviderField::ApiKeyEnv) => ProviderField::Context,
                        Some(ProviderField::Context) => ProviderField::BaseUrl,
                    };
                    form.field = Some(next);
                }
                cx.notify();
            }
            return;
        }
        if accel {
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    let clean = text.replace(['\r', '\n'], "");
                    if let Some(buf) = self.active_settings_buffer_mut() {
                        buf.push_str(&clean);
                    }
                    self.schedule_settings_search();
                    cx.notify();
                }
            }
            return;
        }
        match key {
            "backspace" | "delete" => {
                if let Some(buf) = self.active_settings_buffer_mut() {
                    buf.pop();
                }
            }
            _ => {
                if let Some(ch) = &ev.keystroke.key_char {
                    if let Some(buf) = self.active_settings_buffer_mut() {
                        buf.push_str(ch);
                    }
                }
            }
        }
        self.schedule_settings_search();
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
        let out_sr: u32 = self
            .ws_form
            .out_sample_rate
            .trim()
            .parse()
            .map_err(|_| "Output sample rate must be a number (e.g. 48000).".to_owned())?;
        let out_cfg = bm_protocol::MixOutputConfig {
            format: self.ws_form.out_format,
            quality: self.ws_form.out_quality,
            bitrate: self.ws_form.out_bitrate.trim().to_owned(),
            sample_rate: out_sr,
            channels: self.ws_form.out_channels,
        };
        out_cfg
            .validate()
            .map_err(|e| format!("Output audio: {e}"))?;
        let seg_cfg = bm_protocol::SegmentAudioConfig {
            format: self.ws_form.seg_format,
            quality: self.ws_form.seg_quality,
            bitrate: self.ws_form.seg_bitrate.trim().to_owned(),
            sample_rate: None,
        };
        seg_cfg
            .validate()
            .map_err(|e| format!("Segment audio: {e}"))?;
        Ok(serde_json::json!({
            "range.first": first,
            "range.last": last,
            "crawl.max_ahead": ahead,
            "mix.output": out_cfg,
            "speak.audio": seg_cfg,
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

    pub(crate) fn try_dispatch_settings_action(
        &mut self,
        action: &AppAction,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            AppAction::FocusWsField(field) => {
                self.ws_form.field = Some(*field);
                self.settings_input = None;
                self.needs_modal_focus = true;
                cx.notify();
            }
            AppAction::SetMixOutputFormat(fmt) => {
                self.ws_form.out_format = *fmt;
                self.ws_form.dirty = true;
                cx.notify();
            }
            AppAction::SetMixOutputQuality(q) => {
                self.ws_form.out_quality = *q;
                self.ws_form.dirty = true;
                cx.notify();
            }
            AppAction::SetMixOutputChannels(ch) => {
                self.ws_form.out_channels = *ch;
                self.ws_form.dirty = true;
                cx.notify();
            }
            AppAction::SetSpeakAudioFormat(fmt) => {
                self.ws_form.seg_format = *fmt;
                self.ws_form.dirty = true;
                cx.notify();
            }
            AppAction::SetSpeakAudioQuality(q) => {
                self.ws_form.seg_quality = *q;
                self.ws_form.dirty = true;
                cx.notify();
            }
            AppAction::SaveWorkspaceSettings => self.save_workspace_settings(cx),
            AppAction::ChangeStoreFolder => {
                if let Some(dir) = launcher::pick_store_folder() {
                    self.config.store_dir = dir;
                    let _ = self.config.save_default();
                    self.refresh_from_lock();
                    cx.notify();
                }
            }
            AppAction::RevealStoreFolder => {
                let _ = launcher::reveal_in_finder(&self.config.store_dir);
                cx.notify();
            }
            AppAction::ClearPreviewCache => self.clear_preview_cache(cx),
            AppAction::SetSettingsTab(tab) => {
                self.settings_tab = *tab;
                self.ws_form.field = None;
                self.settings_input = None;
                self.settings_search_due = None;
                match tab {
                    SettingsTab::Providers => {
                        if !self.providers_loaded {
                            self.load_providers(cx);
                        }
                    }
                    SettingsTab::Models => {
                        self.sync_models_form(true);
                        if !self.providers_loaded {
                            self.load_providers(cx);
                        }
                    }
                    SettingsTab::Stats => {
                        if !self.stats_loaded && !self.stats_loading {
                            self.refresh_stats(cx);
                        }
                    }
                    SettingsTab::General => {
                        self.refresh_local_store_stats();
                    }
                }
                cx.notify();
            }
            AppAction::RefreshProviders => {
                self.providers_loaded = false;
                self.providers_loading = false;
                self.load_providers(cx);
                cx.notify();
            }
            AppAction::OpenProviderForm(edit) => {
                self.open_provider_form(edit.clone());
                cx.notify();
            }
            AppAction::ProviderFormField(field) => {
                self.ws_form.field = None;
                self.focus_provider_field(*field);
                cx.notify();
            }
            AppAction::OpenProviderModelSearch => {
                if self
                    .provider_form
                    .as_ref()
                    .is_some_and(|form| form.model_search.is_some())
                {
                    if let Some(form) = self.provider_form.as_mut() {
                        form.model_search = None;
                    }
                    self.settings_search_due = None;
                    self.settings_input = None;
                    cx.notify();
                } else {
                    self.open_provider_model_search(cx);
                }
            }
            AppAction::ProviderModelQueryField => {
                if self
                    .provider_form
                    .as_ref()
                    .is_some_and(|form| form.model_search.is_some())
                {
                    self.ws_form.field = None;
                    self.settings_input = Some(SettingsInput::ProviderModelQuery);
                    self.needs_modal_focus = true;
                }
                cx.notify();
            }
            AppAction::SearchProviderFormModels => {
                self.settings_search_due = None;
                self.search_provider_form_models(cx);
            }
            AppAction::ProviderPickModel(model) => {
                if let Some(form) = self.provider_form.as_mut() {
                    form.model = model.clone();
                    form.model_search = None;
                }
                self.settings_input = None;
                cx.notify();
            }
            AppAction::ProviderSetKind(kind) => {
                if let Some(form) = self.provider_form.as_mut() {
                    form.kind = kind.clone();
                }
                cx.notify();
            }
            AppAction::ProviderToggleEnabled => {
                if let Some(form) = self.provider_form.as_mut() {
                    form.enabled = !form.enabled;
                }
                cx.notify();
            }
            AppAction::ProviderClearKeyToggle => {
                if let Some(form) = self.provider_form.as_mut() {
                    form.clear_key = !form.clear_key;
                    if form.clear_key {
                        form.api_key.clear();
                    }
                }
                cx.notify();
            }
            AppAction::SaveProviderForm => self.save_provider_form(cx),
            AppAction::CancelProviderForm => {
                self.provider_form = None;
                self.settings_search_due = None;
                self.settings_input = None;
                cx.notify();
            }
            AppAction::TestProvider { id, mode, model } => {
                self.test_provider_action(id.clone(), mode.clone(), model.clone(), cx);
            }
            AppAction::OpenProviderModels(id) => {
                self.open_provider_models(id.clone(), cx);
            }
            AppAction::CloseProviderModels => {
                self.provider_models = None;
                self.settings_search_due = None;
                self.settings_input = None;
                cx.notify();
            }
            AppAction::ProviderModelsQueryField => {
                if self.provider_models.is_some() {
                    self.ws_form.field = None;
                    self.settings_input = Some(SettingsInput::ProviderModelsQuery);
                    self.needs_modal_focus = true;
                }
                cx.notify();
            }
            AppAction::RefreshProviderModels => {
                self.settings_search_due = None;
                self.refresh_provider_models(cx);
            }
            AppAction::AddModelToShortlist(model) => {
                self.add_model_to_shortlist_action(model.clone());
                cx.notify();
            }
            AppAction::ClearProviderHealth { id, scope, model } => {
                self.clear_provider_health_action(id.clone(), scope.clone(), model.clone(), cx);
            }
            AppAction::DeleteProvider { id, force } => {
                self.provider_delete_error = None;
                self.delete_provider_action(id.clone(), *force, cx);
            }
            AppAction::OpenModelPicker(target) => {
                self.open_model_picker(target.clone(), cx);
            }
            AppAction::CloseModelPicker => {
                self.model_picker = None;
                self.settings_search_due = None;
                self.settings_input = None;
                cx.notify();
            }
            AppAction::ModelPickerProvider(id) => {
                self.pick_model_provider(id.clone(), cx);
            }
            AppAction::ModelPickerQueryField => {
                if self.model_picker.is_some() {
                    self.ws_form.field = None;
                    self.settings_input = Some(SettingsInput::PickerQuery);
                    self.needs_modal_focus = true;
                }
                cx.notify();
            }
            AppAction::PickerManualField => {
                if self.model_picker.is_some() {
                    self.ws_form.field = None;
                    self.settings_input = Some(SettingsInput::PickerManual);
                    self.needs_modal_focus = true;
                }
                cx.notify();
            }
            AppAction::SearchModelPicker { refresh } => {
                self.settings_search_due = None;
                self.search_model_picker(*refresh, cx);
            }
            AppAction::PickModel(model) => {
                self.pick_model(model.clone());
                cx.notify();
            }
            AppAction::PickManualModel => {
                self.settings_input = None;
                self.pick_manual_model();
                cx.notify();
            }
            AppAction::ClearStepModel { step, fallback } => {
                self.clear_step_model(step.clone(), *fallback);
                cx.notify();
            }
            AppAction::RemoveShortlist(index) => {
                self.remove_shortlist(*index);
                cx.notify();
            }
            AppAction::SaveModelsSettings => self.save_models_settings(cx),
            AppAction::RefreshStats => self.refresh_stats(cx),
            AppAction::StatsFilterField(field) => {
                self.ws_form.field = None;
                self.settings_input = Some(SettingsInput::Stats(*field));
                self.needs_modal_focus = true;
                cx.notify();
            }
            AppAction::ClearStatsFilters => {
                self.stats_filters.clear();
                self.stats_loaded = false;
                self.refresh_stats(cx);
            }
            AppAction::DismissModelsError => {
                self.models_form.error = None;
                cx.notify();
            }
            _ => return false,
        }
        true
    }
}
