//! Provider HTTP calls: single-route requests, failure classification, and decoding.

use super::stream::{read_sse_answer, MAX_UNANSWERED_REASONING_BYTES};
use super::*;
use crate::host::net::is_private;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

const STREAM_IDLE_MAX_SECS: u64 = 30;
const STREAM_TOTAL_MIN_SECS: u64 = 300;

fn build_http_client(timeout_secs: u64, blame: StepId) -> Result<(reqwest::Client, Duration), Failure> {
    let base = timeout_secs.max(1);
    let idle = base.min(STREAM_IDLE_MAX_SECS);
    let total = if base >= 60 {
        base.max(STREAM_TOTAL_MIN_SECS)
    } else {
        base
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10.min(idle)))
        .read_timeout(Duration::from_secs(idle))
        .build()
        .map_err(|e| Failure::new(FailureKind::Config, "client", format!("{e}"), blame, 0))?;
    Ok((client, Duration::from_secs(total)))
}

fn block_on_http<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    let run = move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio current_thread runtime")
            .block_on(future)
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| s.spawn(run).join().expect("http thread panicked"))
    } else {
        run()
    }
}

/// Makes one call to a single model on the provider (no internal model loop).
pub fn call_one(
    provider: &Provider,
    secret: Option<&str>,
    spec: &CallSpec,
    model: &str,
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
    if model.trim().is_empty() {
        return Err(Failure::new(
            FailureKind::Config,
            "no_model",
            "the provider names no model",
            blame,
            0,
        ));
    }
    let url = format!(
        "{}/chat/completions",
        provider.endpoint.base.trim_end_matches('/')
    );
    check_address(&url, provider.allow_private, blame)?;
    let (client, total_budget) = build_http_client(provider.policy.timeout, blame)?;
    block_on_http(try_model(
        &client,
        &url,
        provider,
        secret,
        spec,
        blame,
        messages,
        schema,
        model,
        total_budget,
    ))
    .map_err(|(failure, _)| failure)
}

/// Makes one call to the provider's first model in `spec`, or the next one
/// after a transport failure (the fallback chain).
#[allow(dead_code)]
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
    let (client, total_budget) = build_http_client(provider.policy.timeout, blame)?;
    block_on_http(async {
        let mut last = None;
        for model in &order {
            match try_model(
                &client,
                &url,
                provider,
                secret,
                spec,
                blame,
                messages,
                schema,
                model,
                total_budget,
            )
            .await
            {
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
    })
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
async fn try_model(
    client: &reqwest::Client,
    url: &str,
    provider: &Provider,
    secret: Option<&str>,
    spec: &CallSpec,
    blame: StepId,
    messages: &[Message],
    schema: Option<&Value>,
    model: &str,
    total_budget: Duration,
) -> Result<Answer, (Failure, bool)> {
    let want_reasoning = spec.reasoning > 0;
    match try_model_once(
        client,
        url,
        provider,
        secret,
        spec,
        blame,
        messages,
        schema,
        model,
        total_budget,
        want_reasoning,
    )
    .await
    {
        Err((failure, _)) if want_reasoning && is_reasoning_rejected(&failure) => {
            try_model_once(
                client,
                url,
                provider,
                secret,
                spec,
                blame,
                messages,
                schema,
                model,
                total_budget,
                false,
            )
            .await
        }
        other => other,
    }
}

fn is_reasoning_rejected(failure: &Failure) -> bool {
    if failure.code != "bad_request" {
        return false;
    }
    let why = failure.why.to_ascii_lowercase();
    why.contains("reasoning")
        || why.contains("unknown field")
        || why.contains("unrecognized")
        || why.contains("extra_forbidden")
}

#[allow(clippy::too_many_arguments)]
async fn try_model_once(
    client: &reqwest::Client,
    url: &str,
    provider: &Provider,
    secret: Option<&str>,
    spec: &CallSpec,
    blame: StepId,
    messages: &[Message],
    schema: Option<&Value>,
    model: &str,
    total_budget: Duration,
    include_reasoning: bool,
) -> Result<Answer, (Failure, bool)> {
    let deadline = Instant::now() + total_budget;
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
        "stream": true,
    });
    if include_reasoning && spec.reasoning > 0 {
        body["reasoning"] = serde_json::json!({ "max_tokens": spec.reasoning });
    }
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
    let response = match request.send().await {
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
    let is_sse = status == 200
        && response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
    if is_sse {
        return read_sse_answer(
            response,
            url,
            model,
            level,
            blame,
            deadline,
            MAX_UNANSWERED_REASONING_BYTES,
        )
        .await;
    }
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
    let text = match response.text().await {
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
        402 => {
            return Err((
                Failure::new(
                    FailureKind::Config,
                    "quota",
                    http_why(status, url, &text, "the provider says the account is out of quota"),
                    blame,
                    0,
                ),
                false,
            ));
        }
        429 if speaks_of_quota(&text) => {
            return Err((
                Failure::new(
                    FailureKind::Config,
                    "quota",
                    http_why(status, url, &text, "the provider says the account is out of quota"),
                    blame,
                    0,
                ),
                false,
            ));
        }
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
        404 => {
            return Err((
                Failure::new(
                    FailureKind::Permanent,
                    "model_unavailable",
                    http_why(status, url, &text, "the provider has no such model"),
                    blame,
                    0,
                ),
                false,
            ));
        }
        400 | 422 if speaks_of_model_missing(&text) => {
            return Err((
                Failure::new(
                    FailureKind::Permanent,
                    "model_unavailable",
                    http_why(status, url, &text, "the provider has no such model"),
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
    let choices = value.get("choices").and_then(Value::as_array);
    let choices_len = choices.map_or(0, Vec::len);
    let choice = choices.and_then(|list| list.first());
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
    let refusal = choice
        .and_then(|choice| choice.pointer("/message/refusal"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let block_reason = value
        .pointer("/prompt_feedback/blockReason")
        .or_else(|| value.pointer("/promptFeedback/blockReason"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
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
    let error_message = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(str::to_owned);
    finalize_answer(
        DecodedReply {
            answered_model,
            content,
            finish: finish.to_owned(),
            refusal: refusal.map(str::to_owned),
            block_reason: block_reason.map(str::to_owned),
            choices_len,
            tokens_in,
            tokens_out,
            raw_body: text,
            error_message,
        },
        level,
        blame,
    )
}

pub(super) struct DecodedReply {
    pub answered_model: String,
    pub content: String,
    pub finish: String,
    pub refusal: Option<String>,
    pub block_reason: Option<String>,
    pub choices_len: usize,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub raw_body: String,
    pub error_message: Option<String>,
}

pub(super) fn finalize_answer(
    reply: DecodedReply,
    level: &str,
    blame: StepId,
) -> Result<Answer, (Failure, bool)> {
    let DecodedReply {
        answered_model,
        content,
        finish,
        refusal,
        block_reason,
        choices_len,
        tokens_in,
        tokens_out,
        raw_body,
        error_message,
    } = reply;
    if finish == "length" {
        return Err((
            Failure::new(
                FailureKind::Content,
                "truncated",
                format!(
                    "the provider cut the answer off at its output limit (tokens_out={tokens_out})"
                ),
                blame,
                0,
            ),
            false,
        ));
    }
    let filtered = finish == "content_filter"
        || finish.eq_ignore_ascii_case("safety")
        || finish.eq_ignore_ascii_case("prohibited_content")
        || refusal.is_some()
        || block_reason.is_some();
    if filtered && content.trim().is_empty() {
        let mut details = Vec::new();
        if !finish.is_empty() {
            details.push(format!("finish_reason={finish}"));
        }
        if let Some(reason) = block_reason {
            details.push(format!("block_reason={reason}"));
        }
        if let Some(msg) = refusal {
            details.push(format!("refusal={}", first_bytes(&msg, 200)));
        } else {
            details.push(format!("body={}", first_bytes(&raw_body, 200)));
        }
        return Err((
            Failure::new(
                FailureKind::Content,
                "content_filter",
                format!("the provider filtered the answer ({})", details.join(", ")),
                blame,
                0,
            ),
            false,
        ));
    }
    let json = decode_content(&content, level).ok_or_else(|| {
        let finish_label = if finish.is_empty() { "none" } else { &finish };
        let (kind, why) = if content.trim().is_empty() {
            let mut detail = format!(
                "empty answer (finish_reason={finish_label}, choices={choices_len}, tokens_out={tokens_out})"
            );
            if let Some(msg) = error_message {
                detail.push_str(&format!(": {}", first_bytes(&msg, 200)));
            } else {
                detail.push_str(&format!(": {}", first_bytes(&raw_body, 200)));
            }
            (FailureKind::Transport, detail)
        } else {
            (
                FailureKind::Content,
                format!(
                    "the answer was not JSON (finish_reason={finish_label}, tokens_out={tokens_out}): {}",
                    first_bytes(&content, 200)
                ),
            )
        };
        (Failure::new(kind, "no_answer", why, blame, 0), false)
    })?;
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

pub(super) fn first_bytes(text: &str, max: usize) -> &str {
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
                || said.contains("exceed")
                || said.contains("length")))
}

fn speaks_of_quota(body: &str) -> bool {
    let said = provider_said(body).to_ascii_lowercase();
    said.contains("quota")
        || said.contains("insufficient_quota")
        || said.contains("billing")
        || said.contains("balance")
        || said.contains("credit limit")
}

fn speaks_of_model_missing(body: &str) -> bool {
    let said = provider_said(body).to_ascii_lowercase();
    !said.contains("request_rejected")
        && ((said.contains("model")
            && (said.contains("not found")
                || said.contains("no such")
                || said.contains("does not exist")
                || said.contains("unknown")
                || said.contains("invalid")
                || said.contains("not available")
                || said.contains("unsupported")))
            || said.contains("model_not_found"))
}

pub(crate) fn decode_content(content: &str, level: &str) -> Option<Value> {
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
