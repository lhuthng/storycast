//! Settings providers tab actions: load, add/edit, test, models, health, delete.

use super::*;
use crate::ui::settings::{ModelPickerTarget, ProviderField, ProviderForm, ProviderModelSearch, ProviderModelsPanel};
use serde_json::json;

impl StorycastApp {
    pub(crate) fn load_providers(&mut self, _cx: &mut Context<Self>) {
        if self.providers_loading {
            return;
        }
        let started = self.spawn_conductor_task(|client, tx| async move {
            match client.providers().await {
                Ok(providers) => {
                    let _ = tx.send(UiUpdate::ProvidersLoaded(providers));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::ProvidersLoadFailed(format!("{e:#}")));
                }
            }
        });
        if started {
            self.providers_loading = true;
            self.providers_loaded = true;
        } else {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
    }

    pub(crate) fn open_provider_form(&mut self, edit: Option<String>) {
        self.settings_input = None;
        self.provider_delete_error = None;
        if let Some(id) = edit {
            if let Some(provider) = self.providers.iter().find(|p| p.id == id) {
                self.provider_form = Some(ProviderForm::from_provider(provider));
                return;
            }
        }
        self.provider_form = Some(ProviderForm::new_provider());
    }

    pub(crate) fn open_provider_model_search(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.provider_form.as_mut() {
            form.model_search = Some(ProviderModelSearch {
                loading: true,
                ..ProviderModelSearch::default()
            });
        } else {
            return;
        }
        self.settings_input = Some(crate::ui::settings::SettingsInput::ProviderModelQuery);
        self.needs_modal_focus = true;
        self.search_provider_form_models(cx);
        cx.notify();
    }

    pub(crate) fn search_provider_form_models(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.provider_form.clone() else {
            return;
        };
        let q = form
            .model_search
            .as_ref()
            .map(|search| search.query.trim().to_owned())
            .unwrap_or_default();
        let mut body = json!({
            "id": form.editing,
            "kind": form.kind.trim(),
            "base_url": form.base_url.trim(),
            "model": form.model.trim(),
            "api_key_env": form.api_key_env.trim(),
            "clear_key": form.clear_key,
        });
        if !form.api_key.trim().is_empty() {
            body["api_key"] = json!(form.api_key.trim());
        }
        if let Ok(context) = form.context.trim().parse::<u64>() {
            body["context"] = json!(context);
        }
        if !q.is_empty() {
            body["q"] = json!(q);
        }
        if let Some(search) = self
            .provider_form
            .as_mut()
            .and_then(|form| form.model_search.as_mut())
        {
            search.loading = true;
            search.error = None;
        }
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.search_provider_models_draft(&body).await {
                Ok(response) => {
                    let _ = tx.send(UiUpdate::ProviderModelSearchLoaded(response));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::ProviderModelSearchFailed(format!("{e:#}")));
                }
            }
        });
        if !started {
            if let Some(search) = self
                .provider_form
                .as_mut()
                .and_then(|form| form.model_search.as_mut())
            {
                search.loading = false;
                search.error = Some("Conductor is offline.".to_owned());
            }
        }
        cx.notify();
    }

    pub(crate) fn focus_provider_field(&mut self, field: ProviderField) {
        let Some(form) = self.provider_form.as_mut() else {
            return;
        };
        form.field = Some(field);
        self.settings_input = Some(crate::ui::settings::SettingsInput::ProviderField);
        self.needs_modal_focus = true;
    }

    pub(crate) fn save_provider_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.provider_form.clone() else {
            return;
        };
        let id = form.id.trim().to_owned();
        if id.is_empty() {
            self.set_status(StatusTone::Error, "Provider id is required.");
            cx.notify();
            return;
        }
        let context = match form.context.trim().parse::<u64>() {
            Ok(n) if n > 0 => n,
            _ => {
                self.set_status(StatusTone::Error, "Context must be a positive whole number.");
                cx.notify();
                return;
            }
        };
        let mut body = json!({
            "kind": form.kind.trim(),
            "base_url": form.base_url.trim(),
            "model": form.model.trim(),
            "api_key_env": form.api_key_env.trim(),
            "context": context,
            "enabled": form.enabled,
        });
        if form.clear_key && form.api_key.trim().is_empty() {
            body["clear_key"] = json!(true);
        } else if !form.api_key.trim().is_empty() {
            body["api_key"] = json!(form.api_key.trim());
        }
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.put_provider(&id, &body).await {
                Ok(provider) => {
                    let _ = tx.send(UiUpdate::ProviderSaved(provider));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Save provider failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        self.settings_input = None;
        cx.notify();
    }

    pub(crate) fn delete_provider_action(&mut self, id: String, force: bool, cx: &mut Context<Self>) {
        let id_for_task = id.clone();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.delete_provider(&id_for_task, force).await {
                Ok(()) => {
                    let _ = tx.send(UiUpdate::ProviderDeleted(id_for_task.clone()));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::ProviderDeleteFailed {
                        id,
                        msg: format!("{e:#}"),
                    });
                }
            }
        });
        if started {
            if force {
                self.provider_delete_error = None;
            }
        } else {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn test_provider_action(
        &mut self,
        id: String,
        mode: String,
        model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.test_provider(&id, &mode, model.as_deref()).await {
                Ok(result) => {
                    let _ = tx.send(UiUpdate::ProviderTestDone { id, result });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Provider test failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            if let Some(panel) = self.provider_models.as_mut() {
                panel.loading = false;
                panel.error = Some("Conductor is offline.".to_owned());
            }
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn open_provider_models(&mut self, id: String, cx: &mut Context<Self>) {
        self.provider_models = Some(ProviderModelsPanel {
            provider_id: id.clone(),
            loading: true,
            ..ProviderModelsPanel::default()
        });
        let started = self.spawn_conductor_task(move |client, tx| {
            let event_id = id.clone();
            async move {
            match client.provider_models(&id, None, false).await {
                Ok(response) => {
                    let _ = tx.send(UiUpdate::ProviderModelsLoaded {
                        id: event_id,
                        response,
                    });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::ProviderModelsFailed {
                        id: event_id,
                        msg: format!("{e:#}"),
                    });
                }
            }
        }});
        if !started {
            if let Some(panel) = self.provider_models.as_mut() {
                panel.loading = false;
                panel.error = Some("Conductor is offline.".to_owned());
            }
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn refresh_provider_models(&mut self, cx: &mut Context<Self>) {
        self.search_provider_models_panel(true, cx);
    }

    pub(crate) fn search_provider_models_panel(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let Some(panel) = self.provider_models.as_ref() else {
            return;
        };
        let id = panel.provider_id.clone();
        let query = panel.query.trim().to_owned();
        let query = (!query.is_empty()).then_some(query);
        if let Some(panel) = self.provider_models.as_mut() {
            panel.loading = true;
            panel.error = None;
        }
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let event_id = id.clone();
            match client.provider_models(&id, query.as_deref(), refresh).await {
                Ok(response) => {
                    let _ = tx.send(UiUpdate::ProviderModelsLoaded {
                        id: event_id,
                        response,
                    });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::ProviderModelsFailed {
                        id: event_id,
                        msg: format!("{e:#}"),
                    });
                }
            }
        });
        if !started {
            if let Some(panel) = self.provider_models.as_mut() {
                panel.loading = false;
                panel.error = Some("Conductor is offline.".to_owned());
            }
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn clear_provider_health_action(
        &mut self,
        id: String,
        scope: String,
        model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.clear_provider_health(&id, &scope, model.as_deref()).await {
                Ok(()) => {
                    let _ = tx.send(UiUpdate::ProviderHealthCleared);
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Clear health failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            if let Some(panel) = self.provider_models.as_mut() {
                panel.loading = false;
                panel.error = Some("Conductor is offline.".to_owned());
            }
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn add_model_to_shortlist_action(&mut self, model_id: String) {
        let Some(panel) = self.provider_models.as_ref() else {
            return;
        };
        let provider = panel.provider_id.clone();
        let model = crate::client::ModelRef { provider, model: model_id };
        self.models_form.set_target(&ModelPickerTarget::Shortlist, model);
        self.set_status(StatusTone::Info, "Added model to workspace shortlist; save Models to apply.");
    }
}
