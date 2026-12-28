//! Settings models tab actions: workspace default/shortlist/steps, model picker, stats.

use super::*;
use crate::client::ModelRef;
use crate::ui::settings::{ModelPickerState, ModelPickerTarget};

impl StorycastApp {
    pub(crate) fn sync_models_form(&mut self, preserve_dirty: bool) {
        if preserve_dirty && self.models_form.dirty {
            return;
        }
        let settings = self.snapshot.settings.clone();
        self.models_form.sync(&settings, &self.providers);
    }

    pub(crate) fn open_model_picker(
        &mut self,
        target: ModelPickerTarget,
        cx: &mut Context<Self>,
    ) {
        self.settings_input = None;
        let mut picker = ModelPickerState::new(target);
        if let Some(provider) = self
            .providers
            .iter()
            .find(|provider| provider.enabled)
            .or_else(|| self.providers.first())
        {
            picker.provider = Some(provider.id.clone());
        }
        self.model_picker = Some(picker);
        if !self.providers_loaded {
            self.load_providers(cx);
        }
        if self.providers_loaded && self.model_picker.as_ref().is_some_and(|p| p.provider.is_some()) {
            self.search_model_picker(false, cx);
        }
        cx.notify();
    }

    pub(crate) fn pick_model_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(picker) = self.model_picker.as_mut() {
            picker.provider = Some(id);
            picker.models.clear();
            picker.warning = None;
            picker.error = None;
        }
        self.search_model_picker(false, cx);
    }

    pub(crate) fn search_model_picker(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let Some(picker) = self.model_picker.as_ref() else {
            return;
        };
        let Some(provider) = picker.provider.clone() else {
            if let Some(picker) = self.model_picker.as_mut() {
                picker.error = Some("Choose a provider first.".to_owned());
            }
            cx.notify();
            return;
        };
        let query = picker.query.trim().to_owned();
        let query = (!query.is_empty()).then_some(query);
        if let Some(picker) = self.model_picker.as_mut() {
            picker.loading = true;
            picker.error = None;
        }
        let provider_for_task = provider.clone();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let event_provider = provider_for_task.clone();
            match client
                .provider_models(&provider_for_task, query.as_deref(), refresh)
                .await
            {
                Ok(response) => {
                    let _ = tx.send(UiUpdate::PickerModelsLoaded {
                        provider: event_provider,
                        response,
                    });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::PickerModelsFailed {
                        provider: event_provider,
                        msg: format!("{e:#}"),
                    });
                }
            }
        });
        if !started {
            if let Some(picker) = self.model_picker.as_mut() {
                picker.loading = false;
                picker.error = Some("Conductor is offline.".to_owned());
            }
        }
        cx.notify();
    }

    fn apply_picker_model(&mut self, model: String) {
        let Some(picker) = self.model_picker.as_ref() else {
            return;
        };
        let Some(provider) = picker.provider.clone() else {
            return;
        };
        let target = picker.target.clone();
        if model.trim().is_empty() {
            self.set_status(StatusTone::Error, "Model name is required.");
            return;
        }
        self.models_form.set_target(
            &target,
            ModelRef {
                provider,
                model: model.trim().to_owned(),
            },
        );
        self.model_picker = None;
        self.settings_input = None;
    }

    pub(crate) fn pick_model(&mut self, model: String) {
        self.apply_picker_model(model);
    }

    pub(crate) fn pick_manual_model(&mut self) {
        let Some(picker) = self.model_picker.as_ref() else {
            return;
        };
        let manual = picker.manual.clone();
        self.apply_picker_model(manual);
    }

    pub(crate) fn clear_step_model(&mut self, step: String, fallback: bool) {
        if fallback {
            if let Some(cfg) = self.models_form.steps.get_mut(&step) {
                cfg.fallback = None;
            }
        } else {
            self.models_form.steps.remove(&step);
        }
        self.models_form.dirty = true;
    }

    pub(crate) fn remove_shortlist(&mut self, index: usize) {
        if index < self.models_form.shortlist.len() {
            self.models_form.shortlist.remove(index);
            self.models_form.dirty = true;
        }
    }

    pub(crate) fn save_models_settings(&mut self, cx: &mut Context<Self>) {
        let patch = match self.models_form.to_patch() {
            Ok(patch) => patch,
            Err(msg) => {
                self.models_form.error = Some(msg.clone());
                self.set_status(StatusTone::Error, msg);
                cx.notify();
                return;
            }
        };
        self.models_form.error = None;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.patch_settings(&patch).await {
                Ok(settings) => {
                    let _ = tx.send(UiUpdate::ModelsSaved(settings));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Save model settings failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn refresh_stats(&mut self, cx: &mut Context<Self>) {
        let step = self.stats_filters.step.trim().to_owned();
        let provider = self.stats_filters.provider.trim().to_owned();
        let model = self.stats_filters.model.trim().to_owned();
        self.stats_loading = true;
        self.stats_loaded = false;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let step = (!step.is_empty()).then_some(step);
            let provider = (!provider.is_empty()).then_some(provider);
            let model = (!model.is_empty()).then_some(model);
            match client
                .llm_stats(step.as_deref(), provider.as_deref(), model.as_deref())
                .await
            {
                Ok(stats) => {
                    let _ = tx.send(UiUpdate::StatsLoaded(stats));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::StatsLoadFailed(format!("{e:#}")));
                }
            }
        });
        if !started {
            self.stats_loading = false;
            self.stats_loaded = true;
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }
}
