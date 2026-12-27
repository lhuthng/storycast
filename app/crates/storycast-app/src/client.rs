//! HTTP/JSON + SSE clients for the Conductor and direct Worker control planes.
#![allow(dead_code)]

use anyhow::{bail, Context, Result};
use bm_protocol::{
    CatalogEntry, ConfiguredWorker, ControlEvent, GrantScope, HealthResponse, HostProbe,
    ConductorLock, InstallPackRequest, LogFilter, LogRecord, PackKind, PreflightReport,
    ProbeRequest, RegistryIndex, WorkerGrantResponse, WorkerPolicyPatch, WorkerSummary,
};
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;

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
    pub failed_takes: usize,
    #[serde(default)]
    pub active_jobs: usize,
    #[serde(default)]
    pub active_step: Option<String>,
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
    pub text: String,
    pub mood: Vec<String>,
    pub audio_hash: Option<String>,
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

impl ConductorClient {
    pub fn from_lock(lock: &ConductorLock) -> Result<Self> {
        Self::new(format!("http://127.0.0.1:{}", lock.port), lock.auth_token.clone())
    }

    pub fn from_workspace_dir(workspace_dir: &Path) -> Result<Self> {
        let lock = ConductorLock::read(workspace_dir)?;
        Self::from_lock(&lock)
    }

    pub fn new(base_url: impl Into<String>, auth_token: String) -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            auth_token,
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn health(&self) -> Result<HealthResponse> {
        let resp = self
            .http
            .get(format!("{}/health", self.base_url))
            .send()
            .await
            .context("querying conductor /health")?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn workspace(&self) -> Result<WorkspaceInfo> {
        self.get_json("/workspace").await
    }

    pub async fn settings(&self) -> Result<Value> {
        self.get_json("/settings").await
    }

    pub async fn patch_settings(&self, patch: &Value) -> Result<Value> {
        let resp = self
            .http
            .patch(format!("{}/settings", self.base_url))
            .bearer_auth(&self.auth_token)
            .json(patch)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn chapters(&self) -> Result<Vec<ChapterSummary>> {
        let data: ChaptersResponse = self.get_json("/chapters").await?;
        Ok(data.chapters)
    }

    pub async fn retry_chapter(&self, id: &str) -> Result<()> {
        let _: Value = self
            .post_json(&format!("/chapters/{id}/retry"), &json!({}))
            .await?;
        Ok(())
    }

    pub async fn voices(&self) -> Result<Vec<String>> {
        let v: Value = self.get_json("/voices").await?;
        Ok(v.get("voices")
            .and_then(|a| serde_json::from_value(a.clone()).ok())
            .unwrap_or_default())
    }

    pub async fn scripts(&self) -> Result<Vec<ScriptEntry>> {
        let v: Value = self.get_json("/scripts").await?;
        Ok(v.get("scripts")
            .and_then(|a| serde_json::from_value(a.clone()).ok())
            .unwrap_or_default())
    }

    pub async fn fetch_media_blob(&self, kind: &str, hash: &str) -> Result<Vec<u8>> {
        let resp = self
            .http
            .get(format!("{}/media/blob/{kind}/{hash}", self.base_url))
            .bearer_auth(&self.auth_token)
            .send()
            .await
            .context("fetching media blob")?
            .error_for_status()?;
        Ok(resp.bytes().await?.to_vec())
    }

    pub async fn join_info(&self) -> Result<JoinInfo> {
        self.get_json("/join").await
    }

    pub async fn workers(&self) -> Result<Vec<WorkerSummary>> {
        self.get_json("/workers").await
    }

    pub async fn configured_workers(&self) -> Result<Vec<ConfiguredWorker>> {
        self.get_json("/workers/configured").await
    }

    pub async fn spawn_local_worker(&self) -> Result<()> {
        let _: Value = self.post_json("/workers/local", &json!({})).await?;
        Ok(())
    }

    pub async fn provision_ssh_worker(
        &self,
        host: &str,
        alias: Option<&str>,
        identity_file: Option<&str>,
    ) -> Result<()> {
        let body = json!({
            "host": host,
            "alias": alias,
            "identity_file": identity_file,
        });
        let _: Value = self.post_json("/workers/provision", &body).await?;
        Ok(())
    }

    pub async fn probe_host(&self, req: &ProbeRequest) -> Result<HostProbe> {
        self.post_json("/workers/probe", req).await
    }

    pub async fn mint_worker_token(
        &self,
        worker_id_or_alias: &str,
        scope: GrantScope,
        ttl_secs: Option<u64>,
    ) -> Result<WorkerGrantResponse> {
        let body = json!({ "scope": scope, "ttl_secs": ttl_secs });
        self.post_json(&format!("/workers/{worker_id_or_alias}/token"), &body)
            .await
    }

    pub async fn update_worker_policy(
        &self,
        worker_id_or_alias: &str,
        patch: &WorkerPolicyPatch,
    ) -> Result<WorkerSummary> {
        self.post_json(&format!("/workers/{worker_id_or_alias}/policy"), patch)
            .await
    }

    pub async fn recheck_worker(&self, worker_id_or_alias: &str) -> Result<WorkerSummary> {
        self.post_json(&format!("/workers/{worker_id_or_alias}/recheck"), &json!({}))
            .await
    }

    pub async fn drain_worker(&self, worker_id_or_alias: &str) -> Result<WorkerSummary> {
        self.post_json(&format!("/workers/{worker_id_or_alias}/drain"), &json!({}))
            .await
    }

    pub async fn install_worker_engine(
        &self,
        worker_id: &str,
        engine: Option<&str>,
    ) -> Result<Value> {
        self.post_json(
            &format!("/workers/{worker_id}/install-engine"),
            &json!({ "engine": engine }),
        )
        .await
    }

    pub async fn connect_worker(&self, worker_id: &str) -> Result<()> {
        let _: Value = self
            .post_json(&format!("/workers/{worker_id}/connect"), &json!({}))
            .await?;
        Ok(())
    }

    pub async fn disconnect_worker(&self, worker_id: &str, shutdown: bool) -> Result<()> {
        let action = if shutdown { "shutdown" } else { "disconnect" };
        let _: Value = self
            .post_json(&format!("/workers/{worker_id}/{action}"), &json!({}))
            .await?;
        Ok(())
    }

    pub async fn delete_configured_worker(&self, alias: &str) -> Result<Vec<ConfiguredWorker>> {
        let resp = self
            .http
            .delete(format!("{}/workers/configured/{alias}", self.base_url))
            .bearer_auth(&self.auth_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn shutdown_conductor(&self, shutdown_workers: bool) -> Result<()> {
        let _: Value = self
            .post_json("/shutdown", &json!({ "shutdown_workers": shutdown_workers }))
            .await?;
        Ok(())
    }

    pub async fn logs(&self, filter: &LogFilter) -> Result<Vec<LogRecord>> {
        let mut req = self
            .http
            .get(format!("{}/logs", self.base_url))
            .bearer_auth(&self.auth_token);
        for (k, v) in log_filter_params(filter) {
            req = req.query(&[(k, v)]);
        }
        let resp = req.send().await?.error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn registry_packs(&self) -> Result<Vec<CatalogEntry>> {
        self.get_json("/registry/packs").await
    }

    pub async fn preflight(&self) -> Result<PreflightReport> {
        self.get_json("/preflight").await
    }

    pub async fn install_pack(&self, kind: PackKind, id: &str) -> Result<()> {
        let body = InstallPackRequest {
            kind,
            id: id.to_owned(),
            registry_url: None,
        };
        let _: Value = self.post_json("/packs/install", &body).await?;
        Ok(())
    }

    pub async fn characters(&self) -> Result<Vec<CharacterSummary>> {
        self.get_json("/characters").await
    }

    pub async fn character_segments(
        &self,
        character_id: &str,
        cursor: usize,
        limit: usize,
    ) -> Result<SegmentPage> {
        let resp = self
            .http
            .get(format!("{}/characters/{character_id}/segments", self.base_url))
            .bearer_auth(&self.auth_token)
            .query(&[("cursor", cursor), ("limit", limit)])
            .send()
            .await
            .with_context(|| format!("GET /characters/{character_id}/segments"))?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    pub async fn replace_character_voice(
        &self,
        character_id: &str,
        voice: &str,
        pinned: bool,
        dry_run: bool,
    ) -> Result<ImpactPreview> {
        let body = json!({ "voice": voice, "pinned": pinned, "dry_run": dry_run });
        self.post_json(&format!("/characters/{character_id}/voice"), &body)
            .await
    }

    pub async fn merge_characters(
        &self,
        from: &str,
        into: &str,
        dry_run: bool,
    ) -> Result<ImpactPreview> {
        let body = json!({ "from": from, "into": into, "dry_run": dry_run });
        self.post_json("/characters/merge", &body).await
    }

    pub async fn pause(&self) -> Result<String> {
        self.run_action("/pause").await
    }

    pub async fn resume(&self) -> Result<String> {
        self.run_action("/resume").await
    }

    pub async fn stop(&self) -> Result<String> {
        self.run_action("/stop").await
    }

    /// Subscribes to `GET /events` and forwards decoded `ControlEvent`s until closed.
    pub async fn subscribe_events(&self, tx: mpsc::UnboundedSender<ControlEvent>) -> Result<()> {
        let sse_http = Client::builder().build()?;
        subscribe_sse(&sse_http, &format!("{}/events", self.base_url), &self.auth_token, tx).await
    }

    async fn run_action(&self, path: &str) -> Result<String> {
        let val: Value = self.post_json(path, &json!({})).await?;
        Ok(val
            .get("state")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_owned())
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .get(format!("{}{path}", self.base_url))
            .bearer_auth(&self.auth_token)
            .send()
            .await
            .with_context(|| format!("GET {path}"))?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    async fn post_json<B: Serialize, T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let resp = self
            .http
            .post(format!("{}{path}", self.base_url))
            .bearer_auth(&self.auth_token)
            .json(body)
            .send()
            .await
            .with_context(|| format!("POST {path}"))?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }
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

/// Fetches the public read-only `index.json` catalog from an R2 registry URL.
pub async fn fetch_live_registry(registry_url: &str) -> Result<Vec<CatalogEntry>> {
    let url = format!("{}/index.json", registry_url.trim_end_matches('/'));
    let http = Client::builder().timeout(Duration::from_secs(8)).build()?;
    let index: RegistryIndex = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?
        .error_for_status()?
        .json()
        .await?;
    Ok(index.packs)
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
}
