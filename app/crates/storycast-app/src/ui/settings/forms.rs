//! Settings tab state: providers form/list, workspace model form, model picker.

use crate::client::{
    ModelRef, ProviderInfo, ProviderModel, ProviderModelsResponse,
};
use serde_json::Value;
use std::collections::BTreeMap;

pub const MODEL_STEPS: [(&str, &str); 7] = [
    ("digest.translate", "Translate"),
    ("digest.repair", "Repair"),
    ("digest.judge", "Judge"),
    ("digest.bible", "Bible"),
    ("digest.attribution", "Attribution"),
    ("digest.staging", "Staging"),
    ("digest.sound", "Sound"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Providers,
    Models,
    Stats,
}

impl SettingsTab {
    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::General => "General",
            SettingsTab::Providers => "Providers",
            SettingsTab::Models => "Models",
            SettingsTab::Stats => "Stats",
        }
    }
    pub fn all() -> [SettingsTab; 4] {
        [
            SettingsTab::General,
            SettingsTab::Providers,
            SettingsTab::Models,
            SettingsTab::Stats,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderField {
    Id,
    BaseUrl,
    ApiKey,
    ApiKeyEnv,
    Context,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsFilterField {
    Step,
    Provider,
    Model,
}

#[derive(Debug, Clone, Default)]
pub struct StatsFilters {
    pub step: String,
    pub provider: String,
    pub model: String,
}

impl StatsFilters {
    pub fn active_mut(&mut self, field: StatsFilterField) -> &mut String {
        match field {
            StatsFilterField::Step => &mut self.step,
            StatsFilterField::Provider => &mut self.provider,
            StatsFilterField::Model => &mut self.model,
        }
    }

    pub fn clear(&mut self) {
        self.step.clear();
        self.provider.clear();
        self.model.clear();
    }

    pub fn active(&self, field: StatsFilterField) -> &str {
        match field {
            StatsFilterField::Step => &self.step,
            StatsFilterField::Provider => &self.provider,
            StatsFilterField::Model => &self.model,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsInput {
    ProviderField,
    ProviderModelQuery,
    ProviderModelsQuery,
    PickerQuery,
    PickerManual,
    Stats(StatsFilterField),
}

#[derive(Debug, Clone, Default)]
pub struct ProviderModelSearch {
    pub query: String,
    pub models: Vec<ProviderModel>,
    pub loading: bool,
    pub warning: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ProviderForm {
    pub editing: Option<String>,
    pub id: String,
    pub kind: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub api_key_env: String,
    pub context: String,
    pub enabled: bool,
    pub clear_key: bool,
    pub field: Option<ProviderField>,
    pub model_search: Option<ProviderModelSearch>,
}

impl ProviderForm {
    pub fn new_provider() -> Self {
        Self {
            kind: "openai".to_owned(),
            context: "131072".to_owned(),
            enabled: true,
            model_search: None,
            ..Self::default()
        }
    }

    pub fn from_provider(provider: &ProviderInfo) -> Self {
        Self {
            editing: Some(provider.id.clone()),
            id: provider.id.clone(),
            kind: provider.kind.clone(),
            base_url: provider.base_url.clone(),
            model: provider.model.clone(),
            api_key: String::new(),
            api_key_env: provider.api_key_env.clone().unwrap_or_default(),
            context: provider.context.max(1).to_string(),
            enabled: provider.enabled,
            clear_key: false,
            field: None,
            model_search: None,
        }
    }

    pub fn active_mut(&mut self) -> Option<&mut String> {
        match self.field? {
            ProviderField::Id if self.editing.is_none() => Some(&mut self.id),
            ProviderField::BaseUrl => Some(&mut self.base_url),
            ProviderField::ApiKey => Some(&mut self.api_key),
            ProviderField::ApiKeyEnv => Some(&mut self.api_key_env),
            ProviderField::Context => Some(&mut self.context),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProviderModelsPanel {
    pub provider_id: String,
    pub query: String,
    pub response: Option<ProviderModelsResponse>,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPickerTarget {
    Default,
    StepModel(String),
    StepFallback(String),
    Shortlist,
}

#[derive(Debug, Clone)]
pub struct ModelPickerState {
    pub target: ModelPickerTarget,
    pub provider: Option<String>,
    pub query: String,
    pub manual: String,
    pub models: Vec<ProviderModel>,
    pub warning: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
}

impl ModelPickerState {
    pub fn new(target: ModelPickerTarget) -> Self {
        Self {
            target,
            provider: None,
            query: String::new(),
            manual: String::new(),
            models: Vec::new(),
            warning: None,
            loading: false,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StepModelsForm {
    pub model: Option<ModelRef>,
    pub fallback: Option<ModelRef>,
}

#[derive(Debug, Clone, Default)]
pub struct ModelsForm {
    pub default: Option<ModelRef>,
    pub shortlist: Vec<ModelRef>,
    pub steps: BTreeMap<String, StepModelsForm>,
    pub dirty: bool,
    pub error: Option<String>,
}

fn parse_ref(value: &Value) -> Option<ModelRef> {
    let provider = value
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())?;
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())?;
    Some(ModelRef {
        provider: provider.to_owned(),
        model: model.to_owned(),
    })
}

impl ModelsForm {
    pub fn sync(&mut self, settings: &Value, providers: &[ProviderInfo]) {
        let models = settings.get("models");
        self.default = models
            .and_then(|models| models.get("default"))
            .and_then(parse_ref)
            .or_else(|| {
                let provider = models?.get("llm").and_then(Value::as_str)?.trim();
                if provider.is_empty() {
                    return None;
                }
                let model = providers
                    .iter()
                    .find(|p| p.id == provider)
                    .map(|p| p.model.clone())
                    .filter(|model| !model.is_empty())?;
                Some(ModelRef {
                    provider: provider.to_owned(),
                    model,
                })
            });
        self.shortlist = models
            .and_then(|models| models.get("shortlist"))
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(parse_ref).collect())
            .unwrap_or_default();
        self.steps.clear();
        if let Some(steps) = models
            .and_then(|models| models.get("steps"))
            .and_then(Value::as_object)
        {
            for (step, value) in steps {
                if !MODEL_STEPS.iter().any(|(name, _)| *name == step) {
                    continue;
                }
                let model = value.get("model").and_then(parse_ref);
                let fallback = value.get("fallback").and_then(parse_ref);
                if model.is_some() || fallback.is_some() {
                    self.steps.insert(
                        step.clone(),
                        StepModelsForm { model, fallback },
                    );
                }
            }
        }
        self.dirty = false;
        self.error = None;
    }

    pub fn step_model(&self, step: &str) -> Option<&ModelRef> {
        self.steps.get(step).and_then(|cfg| cfg.model.as_ref())
    }

    pub fn step_fallback(&self, step: &str) -> Option<&ModelRef> {
        self.steps.get(step).and_then(|cfg| cfg.fallback.as_ref())
    }

    pub fn set_target(&mut self, target: &ModelPickerTarget, model: ModelRef) {
        match target {
            ModelPickerTarget::Default => self.default = Some(model),
            ModelPickerTarget::StepModel(step) => {
                self.steps.entry(step.clone()).or_default().model = Some(model);
            }
            ModelPickerTarget::StepFallback(step) => {
                if let Some(cfg) = self.steps.get_mut(step) {
                    if cfg.model.is_some() {
                        cfg.fallback = Some(model);
                    }
                }
            }
            ModelPickerTarget::Shortlist => {
                if !self.shortlist.contains(&model) {
                    self.shortlist.push(model);
                }
            }
        }
        self.dirty = true;
    }

    pub fn to_patch(&self) -> Result<Value, String> {
        let default = self
            .default
            .as_ref()
            .ok_or_else(|| "Select a default model before saving.".to_owned())?;
        let mut steps = serde_json::Map::new();
        for (name, _) in MODEL_STEPS {
            let Some(cfg) = self.steps.get(name) else {
                continue;
            };
            let Some(model) = &cfg.model else {
                if cfg.fallback.is_some() {
                    return Err(format!(
                        "Fallback for {name} needs a designated model."
                    ));
                }
                continue;
            };
            steps.insert(
                name.to_owned(),
                serde_json::json!({
                    "model": model,
                    "fallback": cfg.fallback,
                }),
            );
        }
        let shortlist: Vec<&ModelRef> = self.shortlist.iter().collect();
        Ok(serde_json::json!({
            "models.llm": default.provider,
            "models.default": default,
            "models.shortlist": shortlist,
            "models.steps": steps,
        }))
    }
}

