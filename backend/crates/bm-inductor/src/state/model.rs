//! Model download grants: short-lived host permits for gated worker fetches.

use super::Inner;
use bm_proto::{now_secs, Heartbeat, ModelGrant, ModelState};

/// Long enough for a slow link to finish the weights, short enough to expire
/// without operator action if the worker disappears.
const GRANT_TTL_SECS: u64 = 3600;

#[derive(Debug, Clone)]
pub(crate) struct ModelGrantEntry {
    pub id: String,
    pub worker_id: String,
    pub engine: String,
    pub expires_at: u64,
}

impl Inner {
    pub(crate) fn prune_model_grants(&mut self) {
        let now = now_secs();
        self.model_grants.retain(|g| g.expires_at > now);
    }

    /// The active grant for one worker, if any.
    pub(crate) fn model_grant_for(&mut self, worker_id: &str) -> Option<ModelGrant> {
        self.prune_model_grants();
        self.model_grants
            .iter()
            .rev()
            .find(|g| g.worker_id == worker_id)
            .map(|g| ModelGrant {
                id: g.id.clone(),
                engine: g.engine.clone(),
                expires_at: g.expires_at,
            })
    }

    /// Issue (or reuse) a grant for one worker and engine.
    pub(crate) fn issue_model_grant(
        &mut self,
        worker_id: &str,
        engine: &str,
    ) -> Result<ModelGrant, String> {
        self.issue_model_grant_with(worker_id, engine, bm_core::model::hf_token().is_some())
    }

    pub(crate) fn issue_model_grant_with(
        &mut self,
        worker_id: &str,
        engine: &str,
        has_token: bool,
    ) -> Result<ModelGrant, String> {
        let engine = if engine.trim().is_empty() {
            self.settings.engine.clone()
        } else {
            engine.trim().to_string()
        };
        let Some(source) = bm_core::voices::hf_source(&engine) else {
            return Err(format!("{engine} has no Hugging Face model source"));
        };
        if !self.workers.contains_key(worker_id) {
            return Err(format!("unknown worker {worker_id}"));
        }
        self.prune_model_grants();
        if let Some(existing) = self
            .model_grants
            .iter()
            .rev()
            .find(|g| g.worker_id == worker_id && g.engine == engine)
        {
            return Ok(ModelGrant {
                id: existing.id.clone(),
                engine: existing.engine.clone(),
                expires_at: existing.expires_at,
            });
        }
        if source.gated && !has_token {
            return Err(
                "host has no Hugging Face token — set HF_TOKEN or run `hf auth login` on the host"
                    .into(),
            );
        }
        let now = now_secs();
        let grant = ModelGrant {
            id: bm_core::model::new_grant_id(),
            engine: engine.to_string(),
            expires_at: now + GRANT_TTL_SECS,
        };
        self.model_grants.push(ModelGrantEntry {
            id: grant.id.clone(),
            worker_id: worker_id.to_string(),
            engine: grant.engine.clone(),
            expires_at: grant.expires_at,
        });
        self.push_event(
            "info",
            format!(
                "[{worker_id}] model grant issued for {engine} — host proxies the Hugging Face files"
            ),
        );
        Ok(grant)
    }

    /// A worker reporting `NeedsGrant` gets one at once when the host can sign.
    pub(crate) fn maybe_auto_grant(&mut self, h: &Heartbeat) {
        let Some(status) = h.model.as_ref() else {
            return;
        };
        if status.state != ModelState::NeedsGrant {
            return;
        }
        let engine = if status.engine.is_empty() {
            self.settings.engine.clone()
        } else {
            status.engine.clone()
        };
        let _ = self.issue_model_grant(&h.worker_id, &engine);
    }

    /// Check that a grant is live and names one of its engine's HF files.
    pub(crate) fn model_file_target(&self, id: &str, file: &str) -> Result<String, String> {
        let now = now_secs();
        let grant = self
            .model_grants
            .iter()
            .find(|g| g.id == id && g.expires_at > now)
            .ok_or_else(|| "model grant is unknown or expired".to_string())?;
        let source = bm_core::voices::hf_source(&grant.engine)
            .ok_or_else(|| format!("{} has no Hugging Face model source", grant.engine))?;
        if !source.files.iter().any(|f| f.name == file) {
            return Err(format!(
                "{file} is not a file of the {} model",
                grant.engine
            ));
        }
        Ok(grant.engine.clone())
    }
}
