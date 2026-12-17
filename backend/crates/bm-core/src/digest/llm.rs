use crate::config::{Settings, DEFAULT_GEMINI_URL};
use crate::util::head_chars;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// Why a generation attempt failed.
#[derive(Debug)]
pub enum GenError {
    /// The provider asked us to slow down. Retry after a delay.
    RateLimited(String),
    /// Anything else — do not retry, the prompt or the credentials are wrong.
    Fatal(anyhow::Error),
}

impl std::fmt::Display for GenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GenError::RateLimited(m) => write!(f, "rate limited: {m}"),
            GenError::Fatal(e) => write!(f, "{e}"),
        }
    }
}

/// Which backend actually answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Gemini,
    Openrouter,
    Ollama,
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Backend::Gemini => "gemini",
            Backend::Openrouter => "openrouter",
            Backend::Ollama => "ollama",
        }
    }
}

/// How long one HTTP attempt against a Gemini model may take.
const GEMINI_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(180);

// ---------------------------------------------------------------------------

/// Pull a delay out of a provider error body: `retry in 53.2s` or `"retryDelay": "53s"`.
pub fn parse_retry_delay(s: &str) -> Option<f64> {
    if let Some(idx) = s.find("retry in ") {
        let tail = &s[idx + "retry in ".len()..];
        let num: String = tail
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(v) = num.parse::<f64>() {
            return Some(v);
        }
    }
    if let Some(idx) = s.find("retryDelay") {
        let tail = &s[idx..];
        let num: String = tail
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(v) = num.parse::<f64>() {
            return Some(v);
        }
    }
    None
}

/// How long a rate-limited call may be parked before it retries. A provider's
/// `Retry-After` is a hint, not a promise: one that says "an hour" must not hold
/// a worker for an hour, and the retry ladder would multiply it.
pub const RETRY_WAIT_CAP: f64 = 300.0;

/// The pause before a rate-limited retry: the provider's hint when it gives one,
/// else `default`, never above [`RETRY_WAIT_CAP`].
pub fn retry_wait(hint: Option<f64>, default: f64) -> f64 {
    hint.unwrap_or(default).min(RETRY_WAIT_CAP)
}

/// The error for a provider key this process does not hold.
fn missing_key(var: &str) -> GenError {
    GenError::Fatal(anyhow!(
        "{var} missing — the task carried no key; add one on the inductor with L (:llm) and retry"
    ))
}

async fn generate_ollama(prompt: &str, settings: &Settings) -> Result<(String, Backend), GenError> {
    let body = json!({
        "model": settings.local_model,
        "messages": [{"role": "user", "content": prompt}],
        "stream": false,
        // A schema where the pass has one, else JSON mode. Ollama enforces a
        "format": digest_schema(prompt).unwrap_or_else(|| json!("json")),
        "options": {"temperature": 0, "num_ctx": 16384},
    });
    // NOTE: `ollama_url` is a loopback endpoint by default and this client
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(1800))
        .build()
        .map_err(|e| GenError::Fatal(anyhow!(e)))?;
    let resp = client
        .post(format!("{}/api/chat", settings.ollama_url))
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            GenError::Fatal(anyhow!(
                "cannot reach Ollama at {} ({e}); run: ollama serve",
                settings.ollama_url
            ))
        })?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(GenError::Fatal(anyhow!(
            "ollama error {status}: {}",
            head_chars(&text, 300)
        )));
    }
    let v: Value = serde_json::from_str(&text).map_err(|e| GenError::Fatal(anyhow!(e)))?;
    v.pointer("/message/content")
        .and_then(|c| c.as_str())
        .map(|c| (c.to_string(), Backend::Ollama))
        .ok_or_else(|| GenError::Fatal(anyhow!("ollama response had no message.content")))
}

/// The base a path is appended to: trailing slashes go, and so does a
fn normalize_base(url: &str) -> String {
    let u = url.trim_end_matches('/');
    u.strip_suffix("/chat/completions").unwrap_or(u).to_string()
}

/// The endpoint the Gemini slot talks to: the configured base, or the public
/// inductor that said nothing — and it means "unset", not "the root of this
/// host": an empty base builds `/v1beta/models/…`, a relative URL `reqwest`
fn gemini_base(settings: &Settings) -> String {
    // `trim` before `normalize_base`, which only strips trailing slashes: a
    let base = normalize_base(settings.gemini_url.trim());
    if base.is_empty() {
        DEFAULT_GEMINI_URL.to_string()
    } else {
        base
    }
}

async fn generate_openrouter(
    prompt: &str,
    who: &str,
    settings: &Settings,
) -> Result<(String, Backend), GenError> {
    let key = std::env::var("OPENROUTER_API_KEY").map_err(|_| missing_key("OPENROUTER_API_KEY"))?;
    // Some OpenAI-compatible servers (LM Studio, vLLM) reject `json_object`,
    // so the first body carries it and we retry without it on that 400.
    let body = json!({
        "model": settings.openrouter_model,
        "messages": [{"role": "user", "content": prompt}],
        "temperature": 0,
        "max_tokens": 16384,
        "response_format": {"type": "json_object"},
    });
    let body_plain = json!({
        "model": settings.openrouter_model,
        "messages": [{"role": "user", "content": prompt}],
        "temperature": 0,
        "max_tokens": 16384,
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| GenError::Fatal(anyhow!(e)))?;
    // The name is the provider the operator picked, so a gateway someone named
    // is the one an error blames — never a vendor that was not called.
    let who = if who.trim().is_empty() {
        settings.analyzer.trim()
    } else {
        who.trim()
    };
    // The endpoint is settings, not a constant: the public API by default, a
    let url = format!(
        "{}/chat/completions",
        normalize_base(&settings.openrouter_url)
    );
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {key}"))
        .json(&body)
        .send()
        .await
        .map_err(|e| GenError::Fatal(anyhow!("cannot reach {who} ({e})")))?;
    let mut status = resp.status();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<f64>().ok());
    let mut text = resp.text().await.unwrap_or_default();
    // Some servers reject `response_format: json_object`; retry once without it.
    if status.as_u16() == 400 && text.contains("response_format") {
        let retry_resp = client
            .post(&url)
            .header("Authorization", format!("Bearer {key}"))
            .json(&body_plain)
            .send()
            .await
            .map_err(|e| GenError::Fatal(anyhow!("cannot reach {who} ({e})")))?;
        status = retry_resp.status();
        text = retry_resp.text().await.unwrap_or_default();
    }
    // 429 is quota; 502/503/529 is the provider at peak demand — both are
    if matches!(status.as_u16(), 429 | 502 | 503 | 529) {
        let delay = retry_after.map(|d| d + 2.0).unwrap_or(60.0);
        return Err(GenError::RateLimited(format!(
            "retry in {delay}s: {}",
            head_chars(&text, 200)
        )));
    }
    if !status.is_success() {
        return Err(GenError::Fatal(anyhow!(
            "{who} error {status}: {}",
            head_chars(&text, 200)
        )));
    }
    let v: Value = serde_json::from_str(&text).map_err(|e| GenError::Fatal(anyhow!(e)))?;
    v.pointer("/choices/0/message/content")
        .and_then(|c| c.as_str())
        .map(|c| (c.to_string(), Backend::Openrouter))
        .ok_or_else(|| GenError::Fatal(anyhow!("{who} response had no content")))
}

/// Gemini model chain over REST.
async fn generate_gemini(prompt: &str, settings: &Settings) -> Result<(String, Backend), GenError> {
    let key = std::env::var("GEMINI_API_KEY").map_err(|_| missing_key("GEMINI_API_KEY"))?;
    let base = gemini_base(settings);
    let mut last = String::from("no models configured");
    let chain = analyze_chain(settings);
    if chain.is_empty() {
        // Say so rather than falling through with a reason that reads like a
        return Err(GenError::Fatal(anyhow!(
            "gemini: no models configured — pick one with L (:llm) on the inductor"
        )));
    }
    for model in &chain {
        match try_gemini_model(prompt, &key, &base, model).await {
            ModelNext::Text(t) => return Ok((t, Backend::Gemini)),
            ModelNext::Abort(e) => return Err(GenError::Fatal(e)),
            ModelNext::Skip(reason) => {
                eprintln!("gemini {model} exhausted ({reason}) — next model");
                last = format!("{model}: {reason}");
            }
        }
    }
    Err(GenError::Fatal(anyhow!("gemini chain exhausted ({last})")))
}

/// What one model attempt resolved to: text, the next model, or give up now.
enum ModelNext {
    Text(String),
    Skip(String),
    Abort(anyhow::Error),
}

/// Up to three attempts against one Gemini model.
async fn try_gemini_model(prompt: &str, key: &str, base: &str, model: &str) -> ModelNext {
    let url = format!("{base}/v1beta/models/{model}:generateContent");
    // `responseSchema` where the pass has one, so Gemini constrains decoding to
    let mut config = json!({
        "responseMimeType": "application/json",
        "maxOutputTokens": 16384,
    });
    if let Some(schema) = digest_schema(prompt) {
        config["responseSchema"] = schema;
    }
    let body = json!({
        "contents": [{"parts": [{"text": prompt}]}],
        "generationConfig": config,
    });
    // The default client has **no deadline at all** — without the timeout
    let client = match reqwest::Client::builder()
        .timeout(GEMINI_ATTEMPT_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        // `Abort`, not `Skip`: a client that will not build will not build for
        Err(e) => return ModelNext::Abort(anyhow!(e).context("building the Gemini HTTP client")),
    };
    let mut last = String::from("no attempts ran");
    for attempt in 0..3 {
        let resp = client
            .post(&url)
            // The key rides a header, never the query string. A URL is logged,
            .header("x-goog-api-key", key)
            .json(&body)
            .send()
            .await;
        let (status, text) = match resp {
            Ok(r) => {
                let status = r.status();
                (status, r.text().await.unwrap_or_default())
            }
            Err(e) => {
                // Logged per attempt rather than only summarised at the end:
                eprintln!("gemini {model} attempt {}/3 — transport: {e}", attempt + 1);
                last = format!("transport error: {e}");
                continue;
            }
        };
        if status.is_success() {
            let v: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => return ModelNext::Abort(anyhow!(e).context("gemini response not JSON")),
            };
            return match v
                .pointer("/candidates/0/content/parts/0/text")
                .and_then(|t| t.as_str())
                .map(String::from)
            {
                Some(t) => ModelNext::Text(t),
                None => ModelNext::Abort(anyhow!(
                    "gemini response had no text part: {}",
                    head_chars(&text, 300)
                )),
            };
        }
        match status.as_u16() {
            // Wrong key or bad request: identical for every model, stop now.
            401 | 403 => {
                return ModelNext::Abort(anyhow!(
                    "gemini error {status} on {model}: key or project rejected — {}",
                    head_chars(text.trim(), 200)
                ))
            }
            400 => {
                return ModelNext::Abort(anyhow!(
                    "gemini error 400 on {model}: {}",
                    head_chars(text.trim(), 200)
                ))
            }
            // Unknown model name or its day quota spent: the next model is
            404 => return ModelNext::Skip(format!("{status} ({})", head_chars(text.trim(), 120))),
            _ if text.contains("PerDay") => return ModelNext::Skip("day quota spent".to_string()),
            429 => {
                let wait = retry_wait(parse_retry_delay(&text).map(|d| d + 2.0), 30.0);
                last = format!("429, retry in {wait:.0}s");
                eprintln!(
                    "gemini {model} attempt {}/3 rate-limited, sleeping {:.0}s",
                    attempt + 1,
                    wait
                );
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            }
            _ => {
                // A 5xx used to be silent here — the reason only ever appeared in
                eprintln!(
                    "gemini {model} attempt {}/3 — {status}: {}",
                    attempt + 1,
                    head_chars(text.trim(), 160)
                );
                last = format!("{status}: {}", head_chars(text.trim(), 200));
            }
        }
    }
    ModelNext::Skip(last)
}

/// A decoder-enforced JSON Schema for the pass a prompt asks for, or `None` for
/// any prompt with no contract (an attribution ask, or an old profile).
pub fn digest_schema(prompt: &str) -> Option<Value> {
    if prompt.contains("---STAGING OUTPUT CONTRACT---") {
        Some(staging_schema())
    } else if prompt.contains("---SOUND OUTPUT CONTRACT---") {
        Some(sound_schema())
    } else {
        None
    }
}

/// The staging answer's strict schema: `segments` plus `fixes`, the fields the
fn staging_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "segments": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "source_id": {"type": "string"},
                        "text": {"type": "string"},
                        "mood": {"type": "string"},
                        "scene": {"type": "string"},
                        "music": {"type": "string"},
                        "sound_after": {"type": "string"},
                        "stop_after": {"type": "string"}
                    },
                    "required": ["source_id"]
                }
            },
            "fixes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "source_id": {"type": "string"},
                        "before": {"type": "string"},
                        "after": {"type": "string"}
                    },
                    "required": ["before", "after"]
                }
            }
        },
        "required": ["segments"]
    })
}

/// The sound answer's strict schema: `segments` keyed by the staged line id.
fn sound_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "segments": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "integer"},
                        "text": {"type": "string"},
                        "scene": {"type": "string"},
                        "music": {"type": "string"},
                        "sound_after": {"type": "string"},
                        "stop_after": {"type": "string"}
                    },
                    "required": ["id"]
                }
            }
        },
        "required": ["segments"]
    })
}

fn analyze_chain(settings: &Settings) -> Vec<String> {
    settings
        .analyze_models
        .iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .collect()
}

/// One generation attempt against the configured backend.
pub async fn generate(
    prompt: &str,
    analyzer: &str,
    settings: &Settings,
) -> Result<(String, Backend), GenError> {
    let backend = if !settings.analyzer_backend.trim().is_empty() {
        settings.analyzer_backend.clone()
    } else {
        match analyzer.trim() {
            "gemini" => "gemini".into(),
            "local" => "ollama".into(),
            "openrouter" => "openai".into(),
            "" => {
                return Err(GenError::Fatal(anyhow!(
                    "no LLM provider is active — add a key with L (:llm) on the inductor"
                )))
            }
            other => {
                return Err(GenError::Fatal(anyhow!(
                    "unknown analyzer {other:?} — pick one with L (:llm) on the inductor"
                )))
            }
        }
    };
    // What an error blames: the id the offer names, which a worker's own
    // settings do not hold — they carry the model, the endpoint and the slot.
    let who = match analyzer.trim() {
        "" => settings.analyzer.trim(),
        a => a,
    };
    match backend.as_str() {
        "gemini" => generate_gemini(prompt, settings).await,
        "ollama" => generate_ollama(prompt, settings).await,
        "openai" => generate_openrouter(prompt, who, settings).await,
        other => Err(GenError::Fatal(anyhow!(
            "unknown backend {other:?} — pick a provider with L (:llm) on the inductor"
        ))),
    }
}

/// List the models a provider serves, for the `L` screen's picker.
pub async fn fetch_models(
    provider: &str,
    kind: &str,
    base_url: &str,
    key: &str,
) -> Result<Vec<String>> {
    let base = normalize_base(base_url);
    let base = base.as_str();
    if base.is_empty() {
        anyhow::bail!("{provider} has no base URL set");
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    let (url, req): (String, reqwest::RequestBuilder) = if kind == "gemini" {
        // The base is the operator's endpoint (see `try_gemini_model`), and the
        let url = format!("{base}/v1beta/models");
        let req = client.get(&url);
        let req = if key.trim().is_empty() {
            req
        } else {
            req.header("x-goog-api-key", key)
        };
        (url, req)
    } else if kind == "ollama" {
        (
            format!("{base}/api/tags"),
            client.get(format!("{base}/api/tags")),
        )
    } else {
        let req = client.get(format!("{base}/models"));
        let req = if key.trim().is_empty() {
            req
        } else {
            req.header("Authorization", format!("Bearer {key}"))
        };
        (format!("{base}/models"), req)
    };
    let resp = req
        .send()
        .await
        .map_err(|e| anyhow!("cannot reach {url} ({e})"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!(
            "{provider} returned {status}: {}",
            head_chars(text.trim(), 160)
        );
    }
    let v: Value = serde_json::from_str(&text)?;
    let mut out: Vec<String> = if kind == "gemini" {
        v.pointer("/models")
            .and_then(|m| m.as_array())
            .map(|ms| {
                ms.iter()
                    .filter_map(|m| m.pointer("/name").and_then(|n| n.as_str()))
                    .map(|n| n.strip_prefix("models/").unwrap_or(n).to_string())
                    .collect()
            })
            .unwrap_or_default()
    } else if kind == "ollama" {
        v.pointer("/models")
            .and_then(|m| m.as_array())
            .map(|ms| {
                ms.iter()
                    .filter_map(|m| m.pointer("/name").and_then(|n| n.as_str()))
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        v.pointer("/data")
            .and_then(|m| m.as_array())
            .map(|ms| {
                ms.iter()
                    .filter_map(|m| m.pointer("/id").and_then(|n| n.as_str()))
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    };
    out.sort();
    out.dedup();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-shot HTTP fixture on loopback: records each request's head *and*
    /// The repo's rule for reaching a network-only arm (ROADMAP §1: "pin the
    /// request shape against a local fixture server"), and the only way to pin
    fn fixture_server(
        status: u16,
        response_body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("loopback bind");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen: std::sync::Arc<std::sync::Mutex<Vec<String>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        std::thread::spawn(move || {
            // A fixed budget rather than `incoming()`: with the bug present no
            for stream in listener.incoming().take(4) {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut head = String::new();
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    head.push_str(&line);
                    if line.trim().is_empty() {
                        break;
                    }
                }
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                sink.lock()
                    .unwrap()
                    .push(format!("{head}{}", String::from_utf8_lossy(&body)));
                let reason = match status {
                    200 => "OK",
                    401 => "Unauthorized",
                    404 => "Not Found",
                    _ => "Error",
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{}",
                    response_body.len(),
                    response_body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        (url, seen)
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn gemini_generation_uses_the_configured_endpoint() {
        // The gate the mission was about: `kind: gemini` names the protocol, so
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var("GEMINI_API_KEY").ok();
        std::env::set_var("GEMINI_API_KEY", "k-secret");
        let (url, seen) = fixture_server(
            200,
            r#"{"candidates":[{"content":{"parts":[{"text":"{}"}]}}]}"#,
        );
        let settings = Settings {
            gemini_url: url.clone(),
            analyze_models: vec!["gemini-3.5-flash".into()],
            ..Settings::default()
        };
        let (text, backend) = runtime()
            .block_on(generate_gemini("{}", &settings))
            .expect("the fixture answers");
        assert_eq!(text, "{}");
        assert_eq!(backend, Backend::Gemini);

        let seen = seen.lock().unwrap();
        let req = seen.first().expect("one request arrived");
        // The operator's host, the protocol's path.
        assert!(
            req.starts_with("POST /v1beta/models/gemini-3.5-flash:generateContent HTTP/1.1"),
            "{req}"
        );
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("x-goog-api-key: k-secret"), "{req}");
        // A URL is logged, echoed in errors and read by any proxy in between.
        let request_line = req.lines().next().unwrap_or_default();
        assert!(
            !request_line.contains("k-secret"),
            "the key must not ride the URL: {request_line}"
        );
        assert!(!req.contains("generativelanguage"), "{req}");
        if let Some(k) = saved {
            std::env::set_var("GEMINI_API_KEY", k);
        } else {
            std::env::remove_var("GEMINI_API_KEY");
        }
    }

    #[test]
    fn an_unset_gemini_endpoint_is_the_public_service() {
        // Two ways to be unset: a settings file written before the field, and
        let mut s = Settings::default();
        assert_eq!(gemini_base(&s), DEFAULT_GEMINI_URL);
        s.gemini_url = "   ".into();
        assert_eq!(gemini_base(&s), DEFAULT_GEMINI_URL);
        // A configured one wins, with the trailing slash this path appends to.
        s.gemini_url = "https://gw.example/".into();
        assert_eq!(gemini_base(&s), "https://gw.example");
    }

    #[test]
    fn the_openai_compatible_path_carries_nothing_branded() {
        // One function serves OpenRouter and every custom gateway, so nothing
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var("OPENROUTER_API_KEY").ok();
        std::env::set_var("OPENROUTER_API_KEY", "or-secret");
        let (url, seen) = fixture_server(200, r#"{"choices":[{"message":{"content":"{}"}}]}"#);
        let settings = Settings {
            openrouter_url: url.clone(),
            openrouter_model: "some/model".into(),
            analyzer: "my-gateway".into(),
            ..Settings::default()
        };
        let (text, backend) = runtime()
            .block_on(generate_openrouter("{}", "my-gateway", &settings))
            .expect("the fixture answers");
        assert_eq!(text, "{}");
        assert_eq!(backend, Backend::Openrouter);

        let seen = seen.lock().unwrap();
        let req = seen.first().expect("one request arrived");
        assert!(req.starts_with("POST /chat/completions HTTP/1.1"), "{req}");
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer or-secret"), "{req}");
        assert!(!lower.contains("referer"), "{req}");
        assert!(!lower.contains("x-title"), "{req}");
        assert!(!lower.contains("storycast"), "{req}");
        // The model the operator picked is what is asked for, not a default.
        assert!(req.contains("some/model"), "{req}");
        if let Some(k) = saved {
            std::env::set_var("OPENROUTER_API_KEY", k);
        } else {
            std::env::remove_var("OPENROUTER_API_KEY");
        }
    }

    #[test]
    fn a_provider_the_operator_names_digests_like_a_shipped_one() {
        // The `L` screen's `n` writes a `kind` + `base_url` entry the code has
        // never heard of. Everything after that is the shipped path, and this
        // pins the seam: the offer carries the id, the protocol and the URL,
        // and the key lands in the slot its kind names.
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var("OPENROUTER_API_KEY").ok();
        std::env::set_var("OPENROUTER_API_KEY", "gw-secret");
        let (url, seen) = fixture_server(200, r#"{"choices":[{"message":{"content":"{}"}}]}"#);
        let cfg = crate::config::LlmConfig {
            active: "my-gateway".into(),
            providers: [(
                "my-gateway".to_string(),
                crate::config::ProviderEntry {
                    kind: "openai".into(),
                    base_url: url.clone(),
                    api_key: "gw-secret".into(),
                    model: "some/model".into(),
                },
            )]
            .into_iter()
            .collect(),
        };

        let (analyzer, block) = cfg.offer_analyzer(&Settings::default());
        assert_eq!(analyzer, "my-gateway", "the id is what the offer names");
        assert_eq!(block.backend, "openai");
        assert_eq!(block.openrouter_url, url, "the entry's own endpoint");
        // A box with no settings file of its own runs on the offer alone.
        let settings = Settings::default().with_analyzer_settings(&block);
        assert_eq!(settings.analyzer_backend, "openai");

        let (text, backend) = runtime()
            .block_on(generate("{}", &analyzer, &settings))
            .expect("the fixture answers");
        assert_eq!(text, "{}");
        assert_eq!(backend, Backend::Openrouter);

        let seen = seen.lock().unwrap();
        let req = seen.first().expect("one request arrived");
        assert!(req.starts_with("POST /chat/completions HTTP/1.1"), "{req}");
        assert!(
            req.to_ascii_lowercase()
                .contains("authorization: bearer gw-secret"),
            "{req}"
        );
        assert!(req.contains("some/model"), "{req}");
        if let Some(k) = saved {
            std::env::set_var("OPENROUTER_API_KEY", k);
        } else {
            std::env::remove_var("OPENROUTER_API_KEY");
        }
    }

    #[test]
    fn a_failure_blames_the_provider_the_operator_set_up() {
        // The label is the container's, not a vendor's. A worker holds no
        // `settings.analyzer` — the offer names the id — so a gateway someone
        // added has to be named by what the offer carried, not by OpenRouter.
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var("OPENROUTER_API_KEY").ok();
        std::env::set_var("OPENROUTER_API_KEY", "gw-secret");
        let (url, _seen) = fixture_server(401, r#"{"error":{"message":"Invalid API key"}}"#);
        let settings = Settings {
            analyzer_backend: "openai".into(),
            openrouter_url: url,
            openrouter_model: "some/model".into(),
            ..Settings::default()
        };
        let err = runtime()
            .block_on(generate("{}", "gemini-proxy", &settings))
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("gemini-proxy error 401"), "{msg}");
        assert!(!msg.contains("OpenRouter"), "{msg}");
        if let Some(k) = saved {
            std::env::set_var("OPENROUTER_API_KEY", k);
        } else {
            std::env::remove_var("OPENROUTER_API_KEY");
        }
    }

    #[test]
    fn analyze_chain_uses_only_configured_models() {
        let plain = Settings::default();
        assert_eq!(analyze_chain(&plain), vec!["gemini-3.5-flash"]);
        for models in [vec![], vec![" ".into()]] {
            let empty = Settings {
                analyze_models: models,
                ..Settings::default()
            };
            assert!(analyze_chain(&empty).is_empty());
        }

        let chained = Settings {
            analyze_models: vec![
                " gemini-3.8-flash ".into(),
                " ".into(),
                "gemini-3.5-flash".into(),
            ],
            ..Settings::default()
        };
        assert_eq!(
            analyze_chain(&chained),
            vec!["gemini-3.8-flash", "gemini-3.5-flash"]
        );
    }

    #[test]
    fn only_the_contract_passes_get_a_decoder_schema() {
        let schema = digest_schema("text\n---STAGING OUTPUT CONTRACT---\n{}")
            .expect("the staging pass has a schema");
        assert_eq!(schema["type"], json!("object"));
        assert_eq!(schema["properties"]["segments"]["type"], json!("array"));
        // The staging pass owns the text, its splits and the acting mood only:
        // the per-line fields the carry-forward pass fills stay optional, and a
        // sound field is not even offered (the sound pass owns those).
        let required = schema["properties"]["segments"]["items"]["required"]
            .as_array()
            .expect("items have a required list");
        assert!(required.contains(&json!("source_id")));
        assert!(!required.contains(&json!("text")));
        assert!(!required.contains(&json!("mood")));
        assert!(!required.contains(&json!("sound_after")));

        // The sound pass keys on the staged line id.
        let sound =
            digest_schema("---SOUND OUTPUT CONTRACT---").expect("the sound pass has a schema");
        assert_eq!(
            sound["properties"]["segments"]["items"]["properties"]["id"]["type"],
            json!("integer")
        );

        // The attribution answer carries `mentions`/`speakers` maps the OpenAPI
        assert!(digest_schema("---ATTRIBUTION OUTPUT CONTRACT---").is_none());
        assert!(digest_schema("an old profile with no contract").is_none());
    }

    #[test]
    fn gemini_without_a_key_fails_before_touching_the_network() {
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var("GEMINI_API_KEY").ok();
        std::env::remove_var("GEMINI_API_KEY");
        let err = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(generate_gemini("{}", &Settings::default()))
            .unwrap_err();
        assert!(err.to_string().contains("GEMINI_API_KEY missing"), "{err}");
        // The wording is load-bearing: a provisioned worker holds no key file
        assert!(err.to_string().contains(":llm"), "{err}");
        if let Some(k) = saved {
            std::env::set_var("GEMINI_API_KEY", k);
        }
    }

    #[test]
    fn both_missing_key_errors_name_their_own_variable() {
        // One helper, two callers: the message must not be able to drift into
        for var in ["GEMINI_API_KEY", "OPENROUTER_API_KEY"] {
            let msg = missing_key(var).to_string();
            assert!(msg.starts_with(var), "{msg}");
            assert!(msg.contains(":llm"), "{msg}");
            assert!(msg.len() < 200, "{} chars: {msg}", msg.len());
        }
    }

    #[test]
    fn routing_reads_the_slot_never_the_label() {
        // The slot arrives in `analyzer_backend` (the offer's block); the id
        let _g = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved_g = std::env::var("GEMINI_API_KEY").ok();
        let saved_or = std::env::var("OPENROUTER_API_KEY").ok();
        std::env::remove_var("GEMINI_API_KEY");
        std::env::remove_var("OPENROUTER_API_KEY");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let slot = |backend: &str| Settings {
            analyzer_backend: backend.into(),
            ..Settings::default()
        };
        let err = rt
            .block_on(generate("{}", "tokenharbor", &slot("openai")))
            .unwrap_err();
        assert!(err.to_string().contains("OPENROUTER_API_KEY"), "{err}");
        let err = rt
            .block_on(generate("{}", "tokenharbor", &slot("gemini")))
            .unwrap_err();
        assert!(err.to_string().contains("GEMINI_API_KEY"), "{err}");
        // No slot: the retired wire values still route, anything else refuses.
        let err = rt
            .block_on(generate("{}", "gemini", &Settings::default()))
            .unwrap_err();
        assert!(err.to_string().contains("GEMINI_API_KEY"), "{err}");
        let err = rt
            .block_on(generate("{}", "watson", &Settings::default()))
            .unwrap_err();
        assert!(err.to_string().contains("unknown analyzer"), "{err}");
        if let Some(k) = saved_g {
            std::env::set_var("GEMINI_API_KEY", k);
        }
        if let Some(k) = saved_or {
            std::env::set_var("OPENROUTER_API_KEY", k);
        }
    }

    #[test]
    fn no_active_provider_refuses_rather_than_calling_anything() {
        let err = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(generate("{}", "", &Settings::default()))
            .unwrap_err();
        assert!(err.to_string().contains("no LLM provider"), "{err}");
    }

    #[test]
    fn a_worker_with_no_settings_file_runs_the_inductors_model() {
        // The reported outage, in one assertion. A provisioned box has no
        let remote_box = Settings::default();
        assert_eq!(
            analyze_chain(&remote_box),
            vec!["gemini-3.5-flash"],
            "this is the compiled default that caused the outage — if you are \
             changing it, change this test with it"
        );

        // What the offer carries now.
        let inductor = Settings {
            analyze_models: vec!["gemini-3.5-flash-lite".into()],
            ..Settings::default()
        };
        let effective = remote_box.with_analyzer_settings(&inductor.analyzer_settings());
        assert_eq!(analyze_chain(&effective), vec!["gemini-3.5-flash-lite"]);

        // And an inductor that says nothing leaves the box exactly as it was.
        let silent = remote_box.with_analyzer_settings(&bm_proto::AnalyzerSettings::default());
        assert_eq!(analyze_chain(&silent), analyze_chain(&remote_box));
    }

    #[test]
    fn a_pasted_full_endpoint_is_trimmed_to_its_base() {
        // Providers document the full `…/v1/chat/completions` path; the code
        assert_eq!(
            normalize_base("https://tokenharbor.ai/v1/chat/completions"),
            "https://tokenharbor.ai/v1"
        );
        assert_eq!(
            normalize_base("https://openrouter.ai/api/v1/"),
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(normalize_base(""), "");
    }

    #[test]
    fn retry_delay_parses_both_provider_shapes() {
        assert_eq!(
            parse_retry_delay("... retry in 53.262507263s"),
            Some(53.262507263)
        );
        assert_eq!(parse_retry_delay(r#"{"retryDelay": "53s"}"#), Some(53.0));
        assert_eq!(parse_retry_delay("no hint here"), None);
    }

    #[test]
    fn retry_delay_is_read_only_from_a_number_that_is_there() {
        assert_eq!(parse_retry_delay("retry in 1.5"), Some(1.5));
        assert_eq!(parse_retry_delay("retryDelay: 5"), Some(5.0));
        // `retry in` is checked first, so it wins when both hints appear.
        assert_eq!(parse_retry_delay("retryDelay 9, retry in 3s"), Some(3.0));
        // Only the first hint is read.
        assert_eq!(parse_retry_delay("retry in 10s, retry in 20s"), Some(10.0));
        for bad in [
            "",
            "retry in",
            "retry in ",
            "retry in abc",
            "retry in 12.5.5",
            "retryDelay\": \"soon",
        ] {
            assert_eq!(parse_retry_delay(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_retry_hint_is_capped_so_no_worker_is_parked_for_hours() {
        // A provider `Retry-After: 3600` becomes "retry in 3602s": honored, but
        // never for the whole hour it asks.
        assert_eq!(retry_wait(Some(3602.0), 60.0), RETRY_WAIT_CAP);
        assert_eq!(retry_wait(Some(10.0), 60.0), 10.0);
        assert_eq!(retry_wait(None, 45.0), 45.0);
        // The default backoff is capped too, whatever the attempt number.
        assert_eq!(retry_wait(None, 9999.0), RETRY_WAIT_CAP);
    }
}
