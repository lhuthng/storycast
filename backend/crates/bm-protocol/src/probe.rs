//! Host preflight probe DTOs shared by the kernel, CLI, conductor, and app.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A host's resources and the tools a conductor or worker needs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HostProbe {
    pub host: String,
    pub os: String,
    pub target: String,
    pub cpus: u32,
    pub ram_bytes: u64,
    pub disk_free_bytes: u64,
    pub disk_total_bytes: u64,
    #[serde(default)]
    pub gpu: Option<String>,
    #[serde(default)]
    pub tools: BTreeMap<String, Option<String>>,
    #[serde(default)]
    pub missing_conductor: Vec<String>,
    #[serde(default)]
    pub missing_worker: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// A request to probe one SSH host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeRequest {
    pub host: String,
    #[serde(default)]
    pub identity_file: Option<String>,
}
