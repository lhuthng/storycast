//! HTTP/JSON + SSE clients for the Conductor and direct Worker control planes.
#![allow(dead_code)]

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use bm_protocol::{
    CatalogEntry, ConfiguredWorker, ControlEvent, GrantScope, HealthResponse, HostProbe,
    ConductorLock, InstallPackRequest, LogFilter, LogRecord, PackKind, PreflightReport,
    ProbeRequest, RegistryIndex, WorkerGrantResponse, WorkerPolicyPatch, WorkerSummary,
};
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;

mod conductor;
mod packs;

pub use packs::{
    fetch_live_pack_detail, fetch_live_registry, scan_local_pack_detail, PackDetail, PackFileItem,
};

/// Fleet join info returned by `GET /join`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinInfo {
    pub fleet_addr: String,
    pub local_addr: String,
    pub tls_pin: String,
    pub join_token: String,
    pub command: String,
}

/// Chapter summary returned by `GET /chapters`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterSummary {
    pub id: String,
    pub ordinal: usize,
    pub title: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub crawled: bool,
    #[serde(default)]
    pub digested: bool,
    #[serde(default)]
    pub spoken: bool,
    #[serde(default)]
    pub mixed: bool,
    #[serde(default)]
    pub total_takes: usize,
    #[serde(default)]
    pub spoken_takes: usize,
    #[serde(default)]
    pub stale_takes: usize,
    #[serde(default)]
    pub stale_audio: bool,
    #[serde(default)]
    pub failed_takes: usize,
    #[serde(default)]
    pub active_jobs: usize,
    #[serde(default)]
    pub active_step: Option<String>,
    #[serde(default)]
    pub active_worker: Option<String>,
    #[serde(default)]
    pub audio_hash: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub failed_step: Option<String>,
    #[serde(default)]
    pub failed_reason: Option<String>,
}

/// One provider/model reference in workspace settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRef {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
}

impl ModelRef {
    pub fn label(&self) -> String {
        format!("{} / {}", self.provider, self.model)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyHealthInfo {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub until_ms: Option<u64>,
    #[serde(default)]
    pub fails: u32,
    #[serde(default)]
    pub last_error_kind: Option<String>,
    #[serde(default)]
    pub last_error_code: Option<String>,
    #[serde(default)]
    pub last_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelHealthInfo {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub until_ms: Option<u64>,
    #[serde(default)]
    pub last_error_code: Option<String>,
    #[serde(default)]
    pub last_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderHealthInfo {
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub key: KeyHealthInfo,
    #[serde(default)]
    pub models: BTreeMap<String, ModelHealthInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub context: u64,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub has_key: bool,
    #[serde(default)]
    pub key_hint: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub health: ProviderHealthInfo,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderModel {
    pub id: String,
    #[serde(default)]
    pub context_length: Option<u64>,
    #[serde(default)]
    pub owned_by: Option<String>,
    #[serde(default)]
    pub pricing: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderModelsResponse {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub models: Vec<ProviderModel>,
    #[serde(default)]
    pub fetched_at: u64,
    #[serde(default)]
    pub cached: bool,
    #[serde(default)]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderTestResult {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default)]
    pub models_count: Option<u64>,
    #[serde(default)]
    pub tokens_in: Option<u64>,
    #[serde(default)]
    pub tokens_out: Option<u64>,
    #[serde(default)]
    pub error_kind: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

/// Script/package layer entry returned by `GET /scripts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptEntry {
    pub name: String,
    pub version: String,
    pub layer: String,
}

/// Summary of one character returned by `GET /characters`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterSummary {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub voice: Option<String>,
    pub pinned: bool,
    pub segment_count: usize,
    pub chapter_count: usize,
}

/// One dialogue segment returned by `GET /characters/{id}/segments`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentItem {
    pub chapter_id: String,
    pub chapter_ordinal: usize,
    pub chapter_title: String,
    pub line_id: String,
    #[serde(default)]
    pub speaker: String,
    #[serde(default)]
    pub speaker_name: String,
    #[serde(default)]
    pub voice: Option<String>,
    pub text: String,
    pub mood: Vec<String>,
    pub audio_hash: Option<String>,
    pub duration: Option<f64>,
    #[serde(default)]
    pub stale: bool,
}

/// One voice of the configured voice packs, returned by `GET /voices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceClipInfo {
    pub hash: String,
    pub format: String,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceInfo {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub pack: String,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub clips: Vec<VoiceClipInfo>,
    #[serde(default)]
    pub prompt: Option<String>,
}

/// Chapter metadata in a composition response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompositionChapter {
    pub id: String,
    pub ordinal: usize,
    pub title: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub audio_hash: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub stale_audio: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueItem {
    pub at: f64,
    pub kind: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Full chapter composition returned by `GET /chapters/{id}/composition`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterComposition {
    pub chapter: CompositionChapter,
    #[serde(default)]
    pub items: Vec<SegmentItem>,
    #[serde(default)]
    pub cues: Vec<CueItem>,
    #[serde(default)]
    pub total_takes: usize,
    #[serde(default)]
    pub stale_takes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepFunctionInfo {
    pub id: String,
    #[serde(default)]
    pub package: String,
    #[serde(default)]
    pub hook: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterStageEdge {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub times: Option<u32>,
    #[serde(default)]
    pub declared_by: Vec<StepFunctionInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterStageSubstep {
    pub step: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub kind: String,
    pub status: String,
    #[serde(default)]
    pub completed: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub failed: usize,
    #[serde(default)]
    pub stale: usize,
    #[serde(default)]
    pub active_workers: Vec<String>,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub functions: Vec<StepFunctionInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterStageDetail {
    pub stage: String,
    pub status: String,
    #[serde(default)]
    pub active_workers: Vec<String>,
    #[serde(default)]
    pub last_worker: Option<String>,
    #[serde(default)]
    pub completed: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub failed: usize,
    #[serde(default)]
    pub stale: usize,
    #[serde(default)]
    pub substeps: Vec<ChapterStageSubstep>,
}

/// Detailed pipeline stage progress, full 18-step graph, jumps, and worker attribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterStages {
    pub chapter_id: String,
    pub ordinal: usize,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub stages: Vec<ChapterStageDetail>,
    #[serde(default)]
    pub steps: Vec<ChapterStageSubstep>,
    #[serde(default)]
    pub edges: Vec<ChapterStageEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualPartStatus {
    pub index: u16,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualChunkPrompt {
    pub index: usize,
    pub of: usize,
    pub char_count: usize,
    pub system: String,
    pub user: String,
    pub combined: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualPromptResponse {
    pub chapter_id: String,
    pub step: String,
    pub part_job: bool,
    #[serde(default)]
    pub parts: Vec<ManualPartStatus>,
    #[serde(default)]
    pub selected_part: Option<u16>,
    pub chunked: bool,
    pub default_chunks: usize,
    pub can_combine_single: bool,
    pub single_chunk: bool,
    #[serde(default)]
    pub chunks: Vec<ManualChunkPrompt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualSubmitResponse {
    pub ok: bool,
    pub step: String,
    pub unit: String,
    pub contract: String,
    #[serde(default)]
    pub warnings: Vec<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditionRequest {
    pub voice: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chapter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AuditionAudio {
    pub bytes: Vec<u8>,
    pub format: String,
    pub duration: Option<f64>,
}

/// Cursor-paginated slice of a character's dialogue segments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentPage {
    pub character_id: String,
    pub total: usize,
    pub next_cursor: Option<usize>,
    pub items: Vec<SegmentItem>,
}

/// Exact dry-run invalidation impact preview for voice replace / character merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactPreview {
    pub affected_segments: usize,
    pub affected_chapters: usize,
    pub affected_chapter_ids: Vec<String>,
    #[serde(default)]
    pub affected_takes: usize,
}

#[derive(Debug, Deserialize)]
struct ChaptersResponse {
    chapters: Vec<ChapterSummary>,
}

/// Workspace snapshot returned by `GET /workspace`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub name: String,
    pub dir: String,
    pub conductor_id: String,
    pub settings: Value,
}

/// Authenticated client for a workspace's persistent Conductor server.
#[derive(Clone)]
pub struct ConductorClient {
    base_url: String,
    auth_token: String,
    http: Client,
}

async fn check_status(resp: reqwest::Response) -> Result<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let body = resp.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .or_else(|| v.get("message"))
                .and_then(|s| s.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.trim().to_owned());
    if detail.is_empty() {
        bail!("HTTP {}", status.as_u16());
    }
    bail!("{detail}");
}

/// Direct HTTP/SSE client for a Worker node using a Conductor-minted Worker Grant.
#[derive(Clone)]
pub struct WorkerClient {
    base_url: String,
    grant_token: String,
    http: Client,
}

impl WorkerClient {
    pub fn from_grant(grant: &WorkerGrantResponse) -> Result<Self> {
        if grant.worker_url.trim().is_empty() {
            bail!("worker has no direct inspect_url; use conductor relay");
        }
        Self::new(grant.worker_url.clone(), grant.token.clone())
    }

    pub fn new(base_url: impl Into<String>, grant_token: String) -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .context("building worker HTTP client")?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            grant_token,
            http,
        })
    }

    pub async fn status(&self) -> Result<WorkerSummary> {
        let resp = self
            .http
            .get(format!("{}/status", self.base_url))
            .bearer_auth(&self.grant_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn logs(&self, filter: &LogFilter) -> Result<Vec<LogRecord>> {
        let mut req = self
            .http
            .get(format!("{}/logs", self.base_url))
            .bearer_auth(&self.grant_token);
        for (k, v) in log_filter_params(filter) {
            req = req.query(&[(k, v)]);
        }
        let resp = req.send().await?.error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn update_policy(&self, patch: &WorkerPolicyPatch) -> Result<WorkerSummary> {
        let resp = self
            .http
            .post(format!("{}/policy", self.base_url))
            .bearer_auth(&self.grant_token)
            .json(patch)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn recheck_capabilities(&self) -> Result<WorkerSummary> {
        let resp = self
            .http
            .post(format!("{}/recheck", self.base_url))
            .bearer_auth(&self.grant_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn toggle_drain(&self) -> Result<WorkerSummary> {
        let resp = self
            .http
            .post(format!("{}/drain", self.base_url))
            .bearer_auth(&self.grant_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn subscribe_events(&self, tx: mpsc::UnboundedSender<ControlEvent>) -> Result<()> {
        let sse_http = Client::builder().build()?;
        subscribe_sse(
            &sse_http,
            &format!("{}/events", self.base_url),
            &self.grant_token,
            tx,
        )
        .await
    }
}

/// Applies a worker policy patch directly via Worker Grant when reachable,
/// falling back to relaying through the Conductor on NAT/unreachable errors.
pub async fn update_worker_policy_with_fallback(
    conductor: &ConductorClient,
    worker_id: &str,
    patch: &WorkerPolicyPatch,
) -> Result<WorkerSummary> {
    if let Ok(grant) = conductor
        .mint_worker_token(worker_id, GrantScope::Admin, Some(120))
        .await
    {
        if let Ok(worker) = WorkerClient::from_grant(&grant) {
            if let Ok(summary) = worker.update_policy(patch).await {
                return Ok(summary);
            }
        }
    }
    conductor.update_worker_policy(worker_id, patch).await
}

fn log_filter_params(filter: &LogFilter) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(level) = filter.min_level {
        let s = serde_json::to_string(&level)
            .unwrap_or_default()
            .trim_matches('"')
            .to_owned();
        out.push(("level", s));
    }
    if let Some(step) = &filter.step {
        out.push(("step", step.clone()));
    }
    if let Some(after) = filter.after_seq {
        out.push(("after_seq", after.to_string()));
    }
    if let Some(limit) = filter.limit {
        out.push(("limit", limit.to_string()));
    }
    out
}

/// Parses a single SSE `data:` line into a `ControlEvent`.
pub fn parse_sse_data_line(line: &str) -> Option<ControlEvent> {
    let payload = line.strip_prefix("data:")?.trim();
    if payload.is_empty() {
        return None;
    }
    serde_json::from_str(payload).ok()
}

async fn subscribe_sse(
    http: &Client,
    url: &str,
    token: &str,
    tx: mpsc::UnboundedSender<ControlEvent>,
) -> Result<()> {
    let mut stream = http
        .get(url)
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .bytes_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        buf.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = buf.find('\n') {
            let line = buf[..pos].trim_end_matches('\r').to_owned();
            buf.drain(..=pos);
            if let Some(ev) = parse_sse_data_line(&line) {
                if tx.send(ev).is_err() {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sse_run_state_and_ignores_comments() {
        assert!(parse_sse_data_line(": keepalive").is_none());
        assert!(parse_sse_data_line("data:   ").is_none());
        let ev = parse_sse_data_line(r#"data: {"event":"run_state","state":"paused"}"#).unwrap();
        assert_eq!(
            ev,
            ControlEvent::RunState {
                state: "paused".to_owned()
            }
        );
    }

    #[test]
    fn parse_sse_worker_updated_matches_live_conductor_shape() {
        let line = r#"data: {"event":"worker_updated","worker_id":"w_local","alias":"local","online":true,"draining":false,"capabilities":["ffmpeg","bm-tts"],"priority_chain":{"entries":[{"step":"digest","state":{"state":"active"}}]},"active_jobs":0,"auto_off":{"mode":"never","grace_secs":600},"version":"0.2.4"}"#;
        let ev = parse_sse_data_line(line).expect("worker_updated must deserialize");
        match ev {
            ControlEvent::WorkerUpdated(w) => {
                assert_eq!(w.worker_id, "w_local");
                assert_eq!(w.alias, "local");
                assert!(w.online);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn worker_client_rejects_empty_inspect_url() {
        let grant = WorkerGrantResponse {
            worker_url: String::new(),
            cert_pin: None,
            token: "tok".to_owned(),
            expires_at: 9999,
        };
        assert!(WorkerClient::from_grant(&grant).is_err());
    }
    #[test]
    fn provider_types_deserialize_with_missing_defaults_and_no_key() {
        let provider: ProviderInfo = serde_json::from_value(json!({
            "id": "p",
            "kind": "openai",
            "base_url": "http://127.0.0.1:1/v1",
            "model": "m1",
            "context": 4096,
            "enabled": true,
            "has_key": true,
            "key_hint": "••••1234",
            "health": {
                "key": { "state": "cooling", "until_ms": 123456 },
                "models": { "m1": { "state": "unavailable" } }
            }
        }))
        .unwrap();
        assert_eq!(provider.id, "p");
        assert_eq!(provider.key_hint.as_deref(), Some("••••1234"));
        assert_eq!(provider.health.models["m1"].state, "unavailable");

        let models: ProviderModelsResponse = serde_json::from_value(json!({
            "provider": "p",
            "models": [{ "id": "m1", "context_length": 4096 }]
        }))
        .unwrap();
        assert_eq!(models.models[0].id, "m1");
        assert_eq!(models.models[0].context_length, Some(4096));
    }

    #[test]
    fn provider_health_and_models_events_parse() {
        let event = parse_sse_data_line(r#"data: {"event":"provider_health"}"#).unwrap();
        assert_eq!(event, ControlEvent::ProviderHealth);

        let result: ProviderTestResult = serde_json::from_value(json!({
            "ok": true,
            "mode": "chat",
            "status": 200,
            "model": "m1",
            "latency_ms": 42
        }))
        .unwrap();
        assert!(result.ok);
        assert_eq!(result.model.as_deref(), Some("m1"));
    }

}

