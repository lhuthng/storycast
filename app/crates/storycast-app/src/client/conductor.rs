//! Conductor HTTP/SSE methods.

use super::*;

/// Percent-encodes one URL path segment so IDs with `:`, `#`, `/`, or spaces stay safe.
fn encode_seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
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
            .await?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn import_local(&self, body: &Value) -> Result<Value> {
        let resp = self
            .http
            .post(format!("{}/import", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(120))
            .json(body)
            .send()
            .await
            .context("POST /import")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn providers(&self) -> Result<Vec<ProviderInfo>> {
        let value: Value = self.get_json("/providers").await?;
        let Some(list) = value.get("providers") else {
            return Ok(Vec::new());
        };
        serde_json::from_value(list.clone()).context("decoding /providers list")
    }

    pub async fn put_provider(&self, id: &str, body: &Value) -> Result<ProviderInfo> {
        let id = encode_seg(id);
        let resp = self
            .http
            .put(format!("{}/providers/{id}", self.base_url))
            .bearer_auth(&self.auth_token)
            .json(body)
            .send()
            .await
            .context("PUT /providers")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn delete_provider(&self, id: &str, force: bool) -> Result<()> {
        let id = encode_seg(id);
        let mut req = self
            .http
            .delete(format!("{}/providers/{id}", self.base_url))
            .bearer_auth(&self.auth_token);
        if force {
            req = req.query(&[("force", "true")]);
        }
        let resp = req.send().await.context("DELETE /providers")?;
        let _ = check_status(resp).await?;
        Ok(())
    }

    pub async fn test_provider(
        &self,
        id: &str,
        mode: &str,
        model: Option<&str>,
    ) -> Result<ProviderTestResult> {
        let id = encode_seg(id);
        let mut body = json!({ "mode": mode });
        if let Some(model) = model {
            body["model"] = json!(model);
        }
        let resp = self
            .http
            .post(format!("{}/providers/{id}/test", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(35))
            .json(&body)
            .send()
            .await
            .context("POST /providers/test")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn provider_models(
        &self,
        id: &str,
        q: Option<&str>,
        refresh: bool,
    ) -> Result<ProviderModelsResponse> {
        let id = encode_seg(id);
        let mut req = self
            .http
            .get(format!("{}/providers/{id}/models", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(35));
        if let Some(q) = q.filter(|q| !q.trim().is_empty()) {
            req = req.query(&[("q", q)]);
        }
        if refresh {
            req = req.query(&[("refresh", "true")]);
        }
        let resp = req.send().await.context("GET /providers/models")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn search_provider_models_draft(
        &self,
        body: &Value,
    ) -> Result<ProviderModelsResponse> {
        let resp = self
            .http
            .post(format!("{}/provider-models/search", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(35))
            .json(body)
            .send()
            .await
            .context("POST /provider-models/search")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn clear_provider_health(
        &self,
        id: &str,
        scope: &str,
        model: Option<&str>,
    ) -> Result<()> {
        let id = encode_seg(id);
        let mut body = json!({ "scope": scope });
        if let Some(model) = model {
            body["model"] = json!(model);
        }
        let resp = self
            .http
            .post(format!("{}/providers/{id}/health/clear", self.base_url))
            .bearer_auth(&self.auth_token)
            .json(&body)
            .send()
            .await
            .context("POST /providers/health/clear")?;
        let _ = check_status(resp).await?;
        Ok(())
    }

    pub async fn llm_stats(
        &self,
        step: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<Value> {
        let mut req = self
            .http
            .get(format!("{}/stats", self.base_url))
            .bearer_auth(&self.auth_token);
        if let Some(step) = step.filter(|value| !value.trim().is_empty()) {
            req = req.query(&[("step", step)]);
        }
        if let Some(provider) = provider.filter(|value| !value.trim().is_empty()) {
            req = req.query(&[("provider", provider)]);
        }
        if let Some(model) = model.filter(|value| !value.trim().is_empty()) {
            req = req.query(&[("model", model)]);
        }
        let resp = req.send().await.context("GET /stats")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn chapters(&self) -> Result<Vec<ChapterSummary>> {
        let data: ChaptersResponse = self.get_json("/chapters").await?;
        Ok(data.chapters)
    }

    pub async fn retry_chapter(&self, id: &str) -> Result<()> {
        self.retry_chapter_from(id, None).await
    }

    pub async fn retry_chapter_from(&self, id: &str, from_step: Option<&str>) -> Result<()> {
        let id = encode_seg(id);
        let body = match from_step {
            Some(step) => json!({ "from": step }),
            None => json!({}),
        };
        let resp = self
            .http
            .post(format!("{}/chapters/{id}/retry", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(35))
            .json(&body)
            .send()
            .await
            .context("POST /chapters/retry")?;
        let _ = check_status(resp).await?;
        Ok(())
    }

    pub async fn retry_failed(&self, ids: &[String]) -> Result<()> {
        let resp = self
            .http
            .post(format!("{}/chapters/retry", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(35))
            .json(&json!({ "ids": ids }))
            .send()
            .await
            .context("POST /chapters/retry")?;
        let _ = check_status(resp).await?;
        Ok(())
    }

    pub async fn voices(&self) -> Result<Vec<VoiceInfo>> {
        let v: Value = self.get_json("/voices").await?;
        let Some(arr) = v.get("voices") else {
            return Ok(Vec::new());
        };
        serde_json::from_value(arr.clone()).context("decoding /voices list")
    }

    pub async fn chapter_composition(&self, chapter_id: &str) -> Result<ChapterComposition> {
        let cid = encode_seg(chapter_id);
        self.get_json(&format!("/chapters/{cid}/composition"))
            .await
    }

    pub async fn chapter_stages(&self, chapter_id: &str) -> Result<ChapterStages> {
        let cid = encode_seg(chapter_id);
        self.get_json(&format!("/chapters/{cid}/stages")).await
    }

    pub async fn retake_segment(
        &self,
        chapter_id: &str,
        line_id: &str,
        start: bool,
    ) -> Result<Value> {
        let cid = encode_seg(chapter_id);
        let lid = encode_seg(line_id);
        let resp = self
            .http
            .post(format!("{}/chapters/{cid}/takes/{lid}/retake", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(35))
            .json(&json!({ "start": start }))
            .send()
            .await
            .context("POST /retake")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn audition(&self, request: &AuditionRequest) -> Result<AuditionAudio> {
        let resp = self
            .http
            .post(format!("{}/audition", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(300))
            .json(request)
            .send()
            .await
            .context("POST /audition")?;
        let resp = check_status(resp).await?;
        let value: Value = resp.json().await?;
        let audio = value
            .get("audio")
            .and_then(Value::as_str)
            .context("audition response has no audio")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(audio)
            .context("audition audio is not base64")?;
        Ok(AuditionAudio {
            bytes,
            format: value
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or("wav")
                .to_owned(),
            duration: value.get("duration").and_then(Value::as_f64),
        })
    }

    pub async fn scripts(&self) -> Result<Vec<ScriptEntry>> {
        let v: Value = self.get_json("/scripts").await?;
        let Some(arr) = v.get("scripts") else {
            return Ok(Vec::new());
        };
        serde_json::from_value(arr.clone()).context("decoding /scripts list")
    }

    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    pub async fn fetch_chapter_score(&self, chapter_id: &str) -> Result<Vec<u8>> {
        let chapter_id = encode_seg(chapter_id);
        let resp = self
            .http
            .get(format!("{}/chapters/{chapter_id}/score", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .context("fetching chapter .sco score")?
            .error_for_status()?;
        Ok(resp.bytes().await?.to_vec())
    }

    pub async fn fetch_media_blob(&self, kind: &str, hash: &str) -> Result<Vec<u8>> {
        let kind = encode_seg(kind);
        let hash = encode_seg(hash);
        let resp = self
            .http
            .get(format!("{}/media/blob/{kind}/{hash}", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(60))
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

    pub async fn save_configured_worker(
        &self,
        entry: &ConfiguredWorker,
    ) -> Result<Vec<ConfiguredWorker>> {
        self.post_json("/workers/configured", entry).await
    }

    pub async fn spawn_local_worker(&self) -> Result<()> {
        let _: Value = self.post_json("/workers/local", &json!({})).await?;
        Ok(())
    }

    pub async fn manual_prompt(
        &self,
        chapter_id: &str,
        step: &str,
        part: Option<u16>,
        single_chunk: bool,
    ) -> Result<ManualPromptResponse> {
        let cid = encode_seg(chapter_id);
        let step_seg = encode_seg(step);
        let mut params = vec![("single_chunk", single_chunk.to_string())];
        if let Some(p) = part {
            params.push(("part", p.to_string()));
        }
        let resp = self
            .http
            .get(format!(
                "{}/chapters/{cid}/steps/{step_seg}/manual-prompt",
                self.base_url
            ))
            .bearer_auth(&self.auth_token)
            .query(&params)
            .send()
            .await
            .context("GET /manual-prompt")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn manual_submit(
        &self,
        chapter_id: &str,
        step: &str,
        part: Option<u16>,
        single_chunk: bool,
        answers: &[String],
    ) -> Result<ManualSubmitResponse> {
        let cid = encode_seg(chapter_id);
        let step_seg = encode_seg(step);
        let body = json!({
            "part": part,
            "single_chunk": single_chunk,
            "answers": answers,
        });
        let resp = self
            .http
            .post(format!(
                "{}/chapters/{cid}/steps/{step_seg}/manual-submit",
                self.base_url
            ))
            .bearer_auth(&self.auth_token)
            .json(&body)
            .send()
            .await
            .context("POST /manual-submit")?;
        let resp = check_status(resp).await?;
        Ok(resp.json().await?)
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
        let alias = encode_seg(alias);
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
        let resp = self
            .http
            .post(format!("{}/packs/install", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(300))
            .json(&body)
            .send()
            .await
            .context("POST /packs/install")?;
        let _ = check_status(resp).await?;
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
        let resp = self
            .http
            .post(format!("{}{path}", self.base_url))
            .bearer_auth(&self.auth_token)
            .timeout(Duration::from_secs(35))
            .json(&json!({}))
            .send()
            .await
            .with_context(|| format!("POST {path}"))?;
        let resp = check_status(resp).await?;
        let val: Value = resp.json().await?;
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
