//! SSE (`text/event-stream`) streaming decoder for OpenAI-compatible chat completions.

use super::call::{finalize_answer, first_bytes, DecodedReply};
use crate::failure::{Failure, FailureKind};
use crate::provider::Answer;
use crate::steps::StepId;
use serde_json::Value;
use std::time::Instant;

/// Abort early if a reasoning model emits this many bytes of thinking with zero answer content.
pub(super) const MAX_UNANSWERED_REASONING_BYTES: usize = 32_768;

pub(super) async fn read_sse_answer(
    mut response: reqwest::Response,
    url: &str,
    model: &str,
    level: &str,
    blame: StepId,
    deadline: Instant,
    max_reasoning_bytes: usize,
) -> Result<Answer, (Failure, bool)> {
    let mut buf = Vec::<u8>::new();
    let mut content = String::new();
    let mut refusal = String::new();
    let mut reasoning_bytes: usize = 0;
    let mut finish = String::new();
    let mut answered_model = model.to_owned();
    let mut tokens_in: u64 = 0;
    let mut tokens_out: u64 = 0;
    let mut choices_len: usize = 0;
    let mut block_reason: Option<String> = None;
    let mut stream_error: Option<String> = None;
    let mut done = false;

    while !done {
        if Instant::now() > deadline {
            return Err((
                Failure::new(
                    FailureKind::Timeout,
                    "timeout",
                    format!("{url}: stream exceeded total deadline"),
                    blame,
                    0,
                ),
                false,
            ));
        }
        let next = match response.chunk().await {
            Ok(Some(bytes)) => bytes,
            Ok(None) => break,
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
        buf.extend_from_slice(&next);

        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let raw_line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw_line);
            if process_sse_line(
                &line,
                &mut content,
                &mut refusal,
                &mut reasoning_bytes,
                &mut finish,
                &mut answered_model,
                &mut tokens_in,
                &mut tokens_out,
                &mut choices_len,
                &mut block_reason,
                &mut stream_error,
            ) {
                done = true;
                break;
            }
            if content.trim().is_empty()
                && max_reasoning_bytes > 0
                && reasoning_bytes > max_reasoning_bytes
            {
                return Err((
                    Failure::new(
                        FailureKind::Content,
                        "reasoning_runaway",
                        format!(
                            "model emitted {reasoning_bytes} bytes of reasoning with no answer content"
                        ),
                        blame,
                        0,
                    ),
                    false,
                ));
            }
        }
    }

    if !done && !buf.is_empty() {
        let line = String::from_utf8_lossy(&buf);
        let _ = process_sse_line(
            &line,
            &mut content,
            &mut refusal,
            &mut reasoning_bytes,
            &mut finish,
            &mut answered_model,
            &mut tokens_in,
            &mut tokens_out,
            &mut choices_len,
            &mut block_reason,
            &mut stream_error,
        );
    }

    if let Some(msg) = stream_error {
        return Err((
            Failure::new(
                FailureKind::Transport,
                "server_error",
                format!("stream error from {url}: {}", first_bytes(&msg, 200)),
                blame,
                0,
            ),
            true,
        ));
    }

    finalize_answer(
        DecodedReply {
            answered_model,
            content,
            finish,
            refusal: (!refusal.trim().is_empty()).then_some(refusal),
            block_reason,
            choices_len,
            tokens_in,
            tokens_out,
            raw_body: String::new(),
            error_message: None,
        },
        level,
        blame,
    )
}

#[allow(clippy::too_many_arguments)]
fn process_sse_line(
    line: &str,
    content: &mut String,
    refusal: &mut String,
    reasoning_bytes: &mut usize,
    finish: &mut String,
    answered_model: &mut String,
    tokens_in: &mut u64,
    tokens_out: &mut u64,
    choices_len: &mut usize,
    block_reason: &mut Option<String>,
    stream_error: &mut Option<String>,
) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return false;
    }
    let Some(data) = trimmed.strip_prefix("data:") else {
        return false;
    };
    let payload = data.trim();
    if payload.is_empty() {
        return false;
    }
    if payload == "[DONE]" {
        return true;
    }
    let Ok(chunk) = serde_json::from_str::<Value>(payload) else {
        return false;
    };
    if let Some(msg) = chunk.pointer("/error/message").and_then(Value::as_str) {
        *stream_error = Some(msg.to_owned());
        return true;
    }
    if let Some(m) = chunk.get("model").and_then(Value::as_str) {
        if !m.is_empty() {
            *answered_model = m.to_owned();
        }
    }
    if let Some(u) = chunk.get("usage") {
        if let Some(v) = u.get("prompt_tokens").and_then(Value::as_u64) {
            *tokens_in = v;
        }
        if let Some(v) = u.get("completion_tokens").and_then(Value::as_u64) {
            *tokens_out = v;
        }
    }
    if let Some(br) = chunk
        .pointer("/prompt_feedback/blockReason")
        .or_else(|| chunk.pointer("/promptFeedback/blockReason"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        *block_reason = Some(br.to_owned());
    }
    if let Some(choices) = chunk.get("choices").and_then(Value::as_array) {
        *choices_len = (*choices_len).max(choices.len());
        if let Some(choice) = choices.first() {
            if let Some(f) = choice.get("finish_reason").and_then(Value::as_str) {
                if !f.is_empty() {
                    *finish = f.to_owned();
                }
            }
            if let Some(delta) = choice.get("delta") {
                match delta.get("content") {
                    Some(Value::String(s)) => content.push_str(s),
                    Some(Value::Array(parts)) => {
                        for p in parts {
                            if let Some(t) = p.get("text").and_then(Value::as_str) {
                                content.push_str(t);
                            }
                        }
                    }
                    _ => {}
                }
                if let Some(r) = delta.get("refusal").and_then(Value::as_str) {
                    refusal.push_str(r);
                }
                for key in ["reasoning", "reasoning_content"] {
                    if let Some(r) = delta.get(key).and_then(Value::as_str) {
                        *reasoning_bytes += r.len();
                    }
                }
            }
        }
    }
    false
}
