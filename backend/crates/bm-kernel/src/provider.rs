//! One model provider, as `.bm/llm.json` says (spec §12).

use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::failure::{Failure, FailureKind};
use crate::steps::StepId;

pub(crate) mod registry;
pub(crate) mod call;
pub(crate) mod stream;

pub use call::call_one;
#[allow(unused_imports)]
pub use call::call;

pub(crate) use registry::referenced_llm_json;

fn default_enabled() -> bool {
    true
}

/// One model provider, as `.bm/llm.json` says (spec §12).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    pub name: String,
    pub runtime: Runtime,
    pub endpoint: Endpoint,
    pub models: Vec<String>,
    pub capabilities: Capabilities,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub cost: Cost,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub calls: BTreeMap<String, CallSpec>,
    #[serde(default)]
    pub allow_private: bool,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// The key `.bm/llm.json` holds for this provider, kept out of `ctx.model`.
    #[serde(skip)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Runtime {
    pub kind: String,
    pub wire: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Endpoint {
    pub base: String,
    pub auth: Option<Auth>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Auth {
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capabilities {
    pub json: String,
    pub context: u64,
    pub reasoning: Reasoning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reasoning {
    pub max: u32,
    pub default: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub rpm: u32,
    pub tpm: u32,
    pub concurrency: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            rpm: 60,
            tpm: 200_000,
            concurrency: 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Cost {
    pub r#in: f64,
    pub out: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    pub timeout: u64,
    pub transport_retries: u32,
    pub backoff: Backoff,
    pub breaker: Breaker,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            timeout: 120,
            transport_retries: 3,
            backoff: Backoff::default(),
            breaker: Breaker::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backoff(pub u64, pub u64);

impl Default for Backoff {
    fn default() -> Backoff {
        Backoff(2, 30)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Breaker {
    pub fails: u32,
    pub skip: u64,
}

impl Default for Breaker {
    fn default() -> Breaker {
        Breaker {
            fails: 5,
            skip: 300,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallSpec {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "room_temperature")]
    pub temperature: f64,
    #[serde(default = "default_max_out")]
    pub max_out: u32,
    #[serde(default)]
    pub reasoning: u32,
}

impl Default for CallSpec {
    fn default() -> CallSpec {
        CallSpec {
            model: None,
            temperature: room_temperature(),
            max_out: default_max_out(),
            reasoning: 0,
        }
    }
}

fn room_temperature() -> f64 {
    0.2
}

fn default_max_out() -> u32 {
    4096
}

impl Provider {
    /// What a step calls with: its entry in `calls`, over the chain's first model.
    pub fn spec(&self, step: StepId) -> CallSpec {
        let mut spec = self.calls.get(step.name()).cloned().unwrap_or_default();
        if spec.model.is_none() {
            spec.model = self.models.first().cloned();
        }
        spec
    }
}

/// One message of a call.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: String,
    pub content: String,
}

/// What came back from one call.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub model: String,
    pub text: String,
    pub json: Value,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

#[cfg(test)]
mod tests;
