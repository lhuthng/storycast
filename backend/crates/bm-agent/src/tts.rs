//! Thin HTTP client for the TTS sidecar.

use anyhow::{Context, Result};
use serde_json::json;
use std::time::Duration;

#[derive(Clone)]
pub struct Tts {
    base: String,
    http: reqwest::Client,
}

/// The three answers `/health` can give. See [`Tts::probe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Loaded and serving.
    Up,
    /// A server exists (it answered) but the model is not loaded yet. Wait.
    Loading,
    /// Nothing is listening. Safe to start one.
    Absent,
}

impl Tts {
    pub fn new(base: &str) -> Self {
        Tts {
            base: base.trim_end_matches('/').to_string(),
            // Rendering a long run can take minutes on a slow CPU.
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(900))
                // The sidecar is on loopback, so a proxy must not answer for
                .no_proxy()
                .build()
                .unwrap_or_default(),
        }
    }

    /// What a `/health` probe found.
    /// loading ~2.85 GB of weights and answers 503 while it does, so "a server
    /// is starting" and "nothing is listening" are different answers — and a
    pub async fn probe(&self) -> Health {
        match self
            .http
            .get(format!("{}/health", self.base))
            .timeout(Duration::from_secs(5))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => Health::Up,
            // Any HTTP answer that is not a success is a server that is up and
            Ok(_) => Health::Loading,
            Err(_) => Health::Absent,
        }
    }

    pub async fn health(&self) -> bool {
        matches!(self.probe().await, Health::Up)
    }

    /// Ask the sidecar to exit.
    pub async fn shutdown(&self) -> Result<()> {
        let resp = self
            .http
            .post(format!("{}/shutdown", self.base))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .with_context(|| format!("POST {}/shutdown", self.base))?;
        if !resp.status().is_success() {
            anyhow::bail!("shutdown refused: HTTP {}", resp.status());
        }
        Ok(())
    }

    /// The installed roster as `(label, id)` pairs.
    #[allow(dead_code)]
    pub async fn voices(&self) -> Result<Vec<(String, String)>> {
        let resp = self
            .http
            .get(format!("{}/voices", self.base))
            .send()
            .await
            .with_context(|| format!("GET {}/voices", self.base))?;
        let v: Vec<Vec<String>> = resp.json().await.context("parsing /voices")?;
        Ok(v.into_iter()
            .filter_map(|pair| match pair.as_slice() {
                [label, id] => Some((label.clone(), id.clone())),
                _ => None,
            })
            .collect())
    }

    /// Accent policy + roster + default cast. The sidecar is the authority;
    pub async fn policy(&self) -> Result<serde_json::Value> {
        let resp = self
            .http
            .get(format!("{}/policy", self.base))
            .send()
            .await
            .with_context(|| format!("GET {}/policy", self.base))?;
        resp.json().await.context("parsing /policy")
    }

    /// Whether the process on this port carries the declared-sound judge. The
    /// sidecar answers `404` when it has none; any other answer — 422 for a body
    /// it will not parse, say — means the endpoint is served, which is all this
    /// asks. Not an error channel: a box with no judge is a normal box.
    pub async fn judge_present(&self) -> bool {
        let resp = self
            .http
            .post(format!("{}/judge", self.base))
            .timeout(Duration::from_secs(5))
            .json(&json!({}))
            .send()
            .await;
        matches!(resp, Ok(r) if r.status().as_u16() != 404)
    }

    /// Render one utterance to WAV bytes at the engine's native sample rate.
    pub async fn infer(
        &self,
        text: &str,
        voice: &str,
        temperature: f64,
        silence_p: f64,
        engine: &str,
        expression: &[String],
    ) -> Result<Vec<u8>> {
        validate_request_text(text)?;
        if !expression.is_empty() {
            self.require_expression_support().await?;
        }
        let body = json!({
            "text": text,
            "voice": voice,
            "temperature": temperature,
            "silence_p": silence_p,
            "engine": engine,
            "expression": expression,
        });
        let resp = self
            .http
            .post(format!("{}/infer", self.base))
            .json(&body)
            .send()
            .await
            .with_context(|| format!("POST {}/infer", self.base))?;
        let status = resp.status();
        if !status.is_success() {
            let detail = resp.text().await.unwrap_or_default();
            anyhow::bail!(
                "TTS worker error {status}: {}",
                bm_core::util::head_chars(&detail, 300)
            );
        }
        let bytes = resp.bytes().await.context("reading wav body")?;
        if bytes.len() < 1000 {
            anyhow::bail!(
                "TTS worker returned a suspiciously small wav ({} bytes)",
                bytes.len()
            );
        }
        Ok(bytes.to_vec())
    }

    /// Refuse to send tags to a sidecar that ignores them: it would cache
    /// untagged audio under the tagged take's key.
    async fn require_expression_support(&self) -> Result<()> {
        let policy = self.policy().await?;
        if policy.get("expression").and_then(|v| v.as_bool()) != Some(true) {
            anyhow::bail!(
                "TTS sidecar does not advertise expression support; update the sidecar before rendering expression tags"
            );
        }
        Ok(())
    }
}

fn validate_request_text(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        anyhow::bail!("TTS request text is empty");
    }
    if !bm_core::util::has_speakable_content(text) {
        anyhow::bail!("TTS request has no speakable content (punctuation-only text)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_validation_rejects_empty_and_punctuation_only_text() {
        let empty_error = validate_request_text(" ").unwrap_err().to_string();
        assert!(empty_error.contains("empty"));
        let punctuation_error = validate_request_text(",").unwrap_err().to_string();
        assert!(punctuation_error.contains("punctuation-only"));
        validate_request_text("Ừm!").unwrap();
        validate_request_text("[cười]").unwrap();
    }

    #[tokio::test]
    async fn infer_sends_expression_directives_to_the_sidecar() {
        use axum::{extract::State, routing::post, Json, Router};
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
        let app = Router::new()
            .route(
                "/policy",
                axum::routing::get(|| async {
                    Json(json!({"allowed_voices": [], "expression": true}))
                }),
            )
            .route(
                "/infer",
                post(
                    |State(seen): State<Arc<Mutex<Option<serde_json::Value>>>>,
                     Json(body): Json<serde_json::Value>| async move {
                        *seen.lock().unwrap() = Some(body);
                        vec![0u8; 1200]
                    },
                ),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let tts = Tts::new(&format!("http://{addr}"));
        let bytes = tts
            .infer(
                "Shit, this fucking dog!",
                "j-game/unnamed-19",
                0.9,
                0.18,
                "chatterbox",
                &["[angry]".to_string()],
            )
            .await
            .unwrap();
        assert_eq!(bytes.len(), 1200);
        let body = seen.lock().unwrap().clone().unwrap();
        assert_eq!(body["expression"], serde_json::json!(["[angry]"]));
        assert_eq!(body["text"], "Shit, this fucking dog!");
        assert_eq!(body["engine"], "chatterbox");
    }

    #[tokio::test]
    async fn infer_refuses_expression_when_the_sidecar_predates_the_capability() {
        use axum::{routing::post, Json, Router};
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;
        let calls = Arc::new(AtomicU32::new(0));
        let app = Router::new()
            .route(
                "/policy",
                axum::routing::get(|| async { Json(json!({"allowed_voices": []})) }),
            )
            .route(
                "/infer",
                post({
                    let calls = calls.clone();
                    move || {
                        let calls = calls.clone();
                        async move {
                            calls.fetch_add(1, Ordering::SeqCst);
                            vec![0u8; 1200]
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let tts = Tts::new(&format!("http://{addr}"));
        let err = tts
            .infer(
                "Shit, this fucking dog!",
                "j-game/unnamed-19",
                0.9,
                0.18,
                "chatterbox",
                &["[angry]".to_string()],
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("expression support"), "{err}");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no request was sent");
    }
}
