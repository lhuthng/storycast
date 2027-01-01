//! Control-plane DTOs shared between the conductor, workers, and UI: the
//! `.conductor.lock` file, health and grant payloads, worker summaries, policy
//! patches, and the event stream.

use crate::logs::LogRecord;
use crate::worker::{AutoOffPolicy, PriorityChain};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Lock file written by a running conductor inside its workspace directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConductorLock {
    pub pid: u32,
    pub port: u16,
    pub auth_token: String,
    pub interface: u32,
    pub version: String,
    pub git_sha: String,
    pub workspace: String,
}

impl ConductorLock {
    /// Name of the lock file relative to the workspace directory.
    pub const CONDUCTOR_LOCK_FILE: &str = ".conductor.lock";

    /// Reads and validates the lock file in `workspace_dir`.
    pub fn read(workspace_dir: &Path) -> Result<Self> {
        let path = Self::lock_path(workspace_dir);
        let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Writes the lock file atomically as pretty JSON.
    pub fn write(&self, workspace_dir: &Path) -> Result<()> {
        let path = Self::lock_path(workspace_dir);
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension(format!(
            "lock.tmp-{}",
            std::process::id()
        ));
        fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, &path).with_context(|| format!("placing {}", path.display()))?;
        Ok(())
    }

    /// Removes the lock file; a missing file is not an error.
    pub fn remove(workspace_dir: &Path) {
        match fs::remove_file(Self::lock_path(workspace_dir)) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(_) => {}
        }
    }

    fn lock_path(workspace_dir: &Path) -> PathBuf {
        workspace_dir.join(Self::CONDUCTOR_LOCK_FILE)
    }
}

/// Health probe response from a conductor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub role: String,
    pub version: String,
    pub git_sha: String,
    pub interface: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub state: String,
}

/// Capability level carried by a worker grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrantScope {
    Read,
    Admin,
}

impl GrantScope {
    /// Whether this scope satisfies the `required` scope.
    pub fn allows(self, required: GrantScope) -> bool {
        match self {
            GrantScope::Admin => true,
            GrantScope::Read => required == GrantScope::Read,
        }
    }
}

/// Claims embedded in a worker grant token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerGrantClaims {
    pub conductor_id: String,
    pub worker_id: String,
    pub scope: GrantScope,
    pub exp_unix: u64,
}

/// Grant token response returned to a worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerGrantResponse {
    pub worker_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_pin: Option<String>,
    pub token: String,
    pub expires_at: u64,
}

/// One job a worker is currently running, for live activity views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTaskInfo {
    pub step: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_ordinal: Option<usize>,
}

/// Snapshot of a worker as shown in the control UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerSummary {
    pub worker_id: String,
    pub alias: String,
    pub online: bool,
    pub draining: bool,
    pub capabilities: Vec<String>,
    /// Selected backend id per TTS engine (e.g. `chatterbox -> "mlx"`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub backends: std::collections::BTreeMap<String, String>,
    pub priority_chain: PriorityChain,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_jobs: Option<u16>,
    pub active_jobs: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_step: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_tasks: Vec<ActiveTaskInfo>,
    pub auto_off: AutoOffPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspect_url: Option<String>,
    pub version: String,
}

/// Partial worker policy update; absent fields leave the current value intact.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorkerPolicyPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_chain: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_steps: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_jobs: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_off: Option<AutoOffPolicy>,
}

/// How a saved workspace worker is spawned or reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkerKind {
    Local,
    Ssh {
        host: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity_file: Option<String>,
    },
}

/// Worker configured in a workspace's `settings.json` so Fleet shows it even offline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfiguredWorker {
    pub alias: String,
    #[serde(flatten)]
    pub kind: WorkerKind,
}

/// Event pushed over the control stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ControlEvent {
    Log(LogRecord),
    WorkerUpdated(WorkerSummary),
    WorkerLeft { worker_id: String },
    RunState { state: String },
    ProviderHealth,
}

#[cfg(test)]
mod tests;
