//! One model provider, as `.bm/llm.json` says (spec §12).

use std::collections::BTreeMap;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::failure::{Failure, FailureKind};
use crate::host::net::is_private;
use crate::settings::Settings;
use crate::steps::StepId;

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

/// The provider that `.bm/llm.json` holds under the name `models.llm` names.
/// Returns `None` when `models.llm` names no provider.
pub fn from_llm_file(root: &Path, settings: &Settings) -> Result<Option<Provider>> {
    let Some(id) = settings
        .get("models.llm")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Ok(None);
    };
    let path = root.join(".bm").join("llm.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("no LLM provider {id:?}: {} does not exist", path.display());
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let file: LlmFile = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    let Some(entry) = file.providers.get(id) else {
        bail!("no LLM provider {id:?} in {}", path.display());
    };
    let model = entry.model.trim();
    let base = entry.base_url.trim().trim_end_matches('/');
    if model.is_empty() || base.is_empty() {
        bail!(
            "{}: provider {id:?} needs a base_url and a model",
            path.display()
        );
    }
    let base = match entry.kind.trim() {
        "gemini" if !base.ends_with("/openai") => format!("{base}/v1beta/openai"),
        "ollama" if !base.ends_with("/v1") => format!("{base}/v1"),
        _ => base.to_owned(),
    };
    let mut key = entry.api_key.trim().to_owned();
    if key.is_empty() {
        let env_name = entry.api_key_env.trim();
        if !env_name.is_empty() {
            key = std::env::var(env_name).unwrap_or_default().trim().to_owned();
        }
    }
    let endpoint = Endpoint {
        base: base.clone(),
        auth: (!key.is_empty()).then(|| Auth {
            secret: "llm.json".to_owned(),
        }),
    };
    let allow_private = base.contains("localhost") || base.contains("127.0.0.1");
    let mut calls = BTreeMap::new();
    for (step, max_out) in [
        ("digest.translate", 32768u32),
        ("digest.repair", 16384),
        ("digest.judge", 16384),
        ("digest.bible", 16384),
        ("digest.attribution", 16384),
        ("digest.staging", 16384),
        ("digest.sound", 16384),
    ] {
        calls.insert(
            step.to_owned(),
            CallSpec {
                max_out,
                ..CallSpec::default()
            },
        );
    }
    Ok(Some(Provider {
        name: id.to_owned(),
        runtime: Runtime {
            kind: "http".to_owned(),
            wire: "openai-chat".to_owned(),
        },
        endpoint,
        models: vec![model.to_owned()],
        capabilities: Capabilities {
            json: "none".to_owned(),
            context: 131_072,
            reasoning: Reasoning {
                max: 8000,
                default: 0,
            },
        },
        limits: Limits::default(),
        cost: Cost::default(),
        policy: Policy::default(),
        calls,
        allow_private,
        api_key: (!key.is_empty()).then_some(key),
    }))
}

/// Serializes only the active `models.llm` provider entry from `.bm/llm.json`,
/// so unrelated provider credentials never leave the conductor.
pub(crate) fn active_llm_json(root: &Path, settings: &Settings) -> Result<Option<Vec<u8>>> {
    let Some(id) = settings
        .get("models.llm")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Ok(None);
    };
    let path = root.join(".bm").join("llm.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let doc: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    let Some(entry) = doc.get("providers").and_then(|p| p.get(id)).cloned() else {
        return Ok(None);
    };
    let mut providers = serde_json::Map::new();
    providers.insert(id.to_owned(), entry);
    Ok(Some(serde_json::to_vec(&serde_json::json!({
        "providers": providers,
    }))?))
}

#[derive(Deserialize)]
struct LlmFile {
    #[serde(default)]
    providers: BTreeMap<String, LlmEntry>,
}

#[derive(Deserialize)]
struct LlmEntry {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    api_key_env: String,
    #[serde(default)]
    model: String,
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

/// Makes one call to the provider's first model in `spec`, or the next one
/// after a transport failure (the fallback chain).
pub fn call(
    provider: &Provider,
    secret: Option<&str>,
    spec: &CallSpec,
    blame: StepId,
    messages: &[Message],
    schema: Option<&Value>,
) -> Result<Answer, Failure> {
    if let Some(auth) = &provider.endpoint.auth {
        if secret.is_none() {
            return Err(Failure::new(
                FailureKind::Config,
                "no_secret",
                format!(
                    "the provider wants the secret \"{}\" and the workspace has none",
                    auth.secret
                ),
                blame,
                0,
            ));
        }
    }
    let first = spec
        .model
        .as_deref()
        .or_else(|| provider.models.first().map(String::as_str));
    let Some(first) = first else {
        return Err(Failure::new(
            FailureKind::Config,
            "no_model",
            "the provider names no model",
            blame,
            0,
        ));
    };
    let mut order: Vec<&str> = Vec::new();
    if let Some(at) = provider.models.iter().position(|model| model == first) {
        order.push(provider.models[at].as_str());
        for (index, model) in provider.models.iter().enumerate() {
            if index != at {
                order.push(model.as_str());
            }
        }
    } else {
        order.push(first);
    }
    let url = format!(
        "{}/chat/completions",
        provider.endpoint.base.trim_end_matches('/')
    );
    check_address(&url, provider.allow_private, blame)?;
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(provider.policy.timeout.max(1)))
        .build()
        .map_err(|e| Failure::new(FailureKind::Config, "client", format!("{e}"), blame, 0))?;
    let mut last = None;
    for model in &order {
        match try_model(
            &client, &url, provider, secret, spec, blame, messages, schema, model,
        ) {
            Ok(answer) => return Ok(answer),
            Err((failure, fallback)) => {
                if fallback {
                    last = Some(failure);
                } else {
                    return Err(failure);
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| {
        Failure::new(
            FailureKind::Transport,
            "connect",
            format!("no request to {url}"),
            blame,
            0,
        )
    }))
}

/// The address under the trust rule of a crawler's fetch (spec §18).
pub(crate) fn check_address(url: &str, allow_private: bool, blame: StepId) -> Result<(), Failure> {
    let at = reqwest::Url::parse(url).map_err(|e| {
        Failure::new(
            FailureKind::Config,
            "bad_url",
            format!("{url:?} is not a URL: {e}"),
            blame,
            0,
        )
    })?;
    if !matches!(at.scheme(), "http" | "https") {
        return Err(Failure::new(
            FailureKind::Config,
            "bad_scheme",
            format!("{url:?}: a provider is reached over http or https"),
            blame,
            0,
        ));
    }
    if allow_private {
        return Ok(());
    }
    let host = at.host_str().unwrap_or_default().to_owned();
    let port = at.port_or_known_default().unwrap_or(80);
    let literal = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .ok();
    let addresses: Vec<IpAddr> = match literal {
        Some(ip) => vec![ip],
        None => (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| {
                Failure::new(
                    FailureKind::Transport,
                    "connect",
                    format!("{host}: {e}"),
                    blame,
                    0,
                )
            })?
            .map(|at| at.ip())
            .collect(),
    };
    if addresses.iter().any(is_private) {
        return Err(Failure::new(
            FailureKind::Config,
            "private_address",
            format!("{url:?} is a private, loopback or link-local address"),
            blame,
            0,
        ));
    }
    Ok(())
}

/// One model of the chain: one request, decoded by the provider's JSON level.
/// The flag says whether a transport failure may move on to the next model.
#[allow(clippy::too_many_arguments)]
fn try_model(
    client: &reqwest::blocking::Client,
    url: &str,
    provider: &Provider,
    secret: Option<&str>,
    spec: &CallSpec,
    blame: StepId,
    messages: &[Message],
    schema: Option<&Value>,
    model: &str,
) -> Result<Answer, (Failure, bool)> {
    let level = provider.capabilities.json.as_str();
    let mut body = serde_json::json!({
        "model": model,
        "messages": messages
            .iter()
            .map(|message| serde_json::json!({
                "role": message.role,
                "content": message.content,
            }))
            .collect::<Vec<_>>(),
        "temperature": spec.temperature,
        "max_tokens": spec.max_out,
    });
    match level {
        "none" => {}
        "schema" if schema.is_some() => {
            body["response_format"] = serde_json::json!({
                "type": "json_schema",
                "json_schema": {
                    "name": "out",
                    "strict": true,
                    "schema": schema.unwrap_or(&Value::Null),
                },
            });
        }
        _ => {
            body["response_format"] = serde_json::json!({ "type": "json_object" });
        }
    }
    let mut request = client
        .post(url)
        .header("content-type", "application/json")
        .json(&body);
    if provider.endpoint.auth.is_some() {
        if let Some(secret) = secret {
            request = request.header("authorization", format!("Bearer {secret}"));
        }
    }
    let response = match request.send() {
        Ok(response) => response,
        Err(e) => {
            let failure = if e.is_timeout() {
                Failure::new(
                    FailureKind::Timeout,
                    "timeout",
                    format!("{url}: {e}"),
                    blame,
                    0,
                )
            } else {
                Failure::new(
                    FailureKind::Transport,
                    "connect",
                    format!("{url}: {e}"),
                    blame,
                    0,
                )
            };
            let fallback = failure.kind == FailureKind::Transport;
            return Err((failure, fallback));
        }
    };
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse::<u64>().ok());
    let request_id = response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let text = match response.text() {
        Ok(text) => text,
        Err(e) => {
            let (kind, code) = if e.is_timeout() {
                (FailureKind::Timeout, "timeout")
            } else {
                (FailureKind::Transport, "read")
            };
            return Err((
                Failure::new(kind, code, format!("{url}: {e}"), blame, 0),
                kind == FailureKind::Transport,
            ));
        }
    };
    match status {
        200 => {}
        429 => {
            let mut failure = Failure::new(
                FailureKind::Rate,
                "rate_limited",
                http_why(status, url, &text, "the provider's rate limit"),
                blame,
                0,
            );
            failure.retry_after = retry_after;
            return Err((failure, false));
        }
        401 | 403 => {
            return Err((
                Failure::new(
                    FailureKind::Config,
                    "auth",
                    http_why(status, url, &text, "the provider refused the key"),
                    blame,
                    0,
                ),
                false,
            ));
        }
        400 | 413 if speaks_of_context(&text) => {
            return Err((
                Failure::new(
                    FailureKind::Context,
                    "too_long",
                    http_why(
                        status,
                        url,
                        &text,
                        "the provider refused the call as too long",
                    ),
                    blame,
                    0,
                ),
                false,
            ));
        }
        400 if text.contains("request_rejected") => {
            let mut why = http_why(status, url, &text, "the provider rejected the request");
            if let Some(id) = &request_id {
                why.push_str(&format!(" (request {id})"));
            }
            return Err((
                Failure::new(FailureKind::Permanent, "rejected", why, blame, 0),
                false,
            ));
        }
        500..=599 => {
            return Err((
                Failure::new(
                    FailureKind::Transport,
                    "server_error",
                    http_why(status, url, &text, "the provider failed"),
                    blame,
                    0,
                ),
                true,
            ));
        }
        _ => {
            return Err((
                Failure::new(
                    FailureKind::Config,
                    "bad_request",
                    http_why(status, url, &text, "the provider refused the call"),
                    blame,
                    0,
                ),
                false,
            ));
        }
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| {
        (
            Failure::new(
                FailureKind::Content,
                "no_answer",
                format!(
                    "the provider's answer was not JSON: {}",
                    first_bytes(&text, 200)
                ),
                blame,
                0,
            ),
            false,
        )
    })?;
    let choice = value.get("choices").and_then(|choices| choices.get(0));
    let content = match choice.and_then(|choice| choice.pointer("/message/content")) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    let finish = choice
        .and_then(|choice| choice.get("finish_reason"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if finish == "length" {
        return Err((
            Failure::new(
                FailureKind::Content,
                "truncated",
                "the provider cut the answer off at its output limit",
                blame,
                0,
            ),
            false,
        ));
    }
    let json = decode_content(&content, level).ok_or_else(|| {
        let kind = if content.trim().is_empty() {
            FailureKind::Transport
        } else {
            FailureKind::Content
        };
        (
            Failure::new(
                kind,
                "no_answer",
                format!("the answer was not JSON: {}", first_bytes(&content, 200)),
                blame,
                0,
            ),
            false,
        )
    })?;
    let tokens_in = value
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let tokens_out = value
        .pointer("/usage/completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let answered_model = value
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(model)
        .to_owned();
    Ok(Answer {
        model: answered_model,
        text: content,
        json,
        tokens_in,
        tokens_out,
    })
}

/// A failure whose `why` ends with what the provider said.
fn http_why(status: u16, url: &str, body: &str, lead: &str) -> String {
    format!("{lead}: HTTP {status} from {url}: {}", provider_said(body))
}

/// The provider's `error.message`, or the first 200 bytes of the body.
fn provider_said(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(message) = value.pointer("/error/message").and_then(Value::as_str) {
            return message.to_owned();
        }
    }
    first_bytes(body, 200).trim().to_owned()
}

fn first_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn speaks_of_context(body: &str) -> bool {
    let said = provider_said(body).to_ascii_lowercase();
    said.contains("context")
        || said.contains("too long")
        || (said.contains("token")
            && (said.contains("limit")
                || said.contains("maximum")
                || said.contains("max ")
                || said.contains("exceed")))
}

fn decode_content(content: &str, level: &str) -> Option<Value> {
    if level != "none" {
        return serde_json::from_str::<Value>(content.trim()).ok();
    }
    let bytes = content.as_bytes();
    for at in 0..bytes.len() {
        if bytes[at] != b'{' && bytes[at] != b'[' {
            continue;
        }
        if let Some(end) = balanced_end(bytes, at) {
            if let Ok(value) = serde_json::from_slice::<Value>(&bytes[at..end]) {
                return Some(value);
            }
        }
    }
    None
}

/// Where the JSON value that opens at `start` closes, or `None` if it does not.
fn balanced_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut stack = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for (at, &byte) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => stack.push(b'}'),
            b'[' => stack.push(b']'),
            b'}' | b']' => {
                if stack.pop() != Some(byte) {
                    return None;
                }
                if stack.is_empty() {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests;
