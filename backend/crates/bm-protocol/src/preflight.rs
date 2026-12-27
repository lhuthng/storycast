//! Preflight DTOs: resource checks the Conductor reports before a run starts,
//! along with the one-click fixes the UI can offer.

use serde::{Deserialize, Serialize};

use crate::registry::PackKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightSeverity {
    Blocker,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PreflightFix {
    InstallPack {
        kind: PackKind,
        id: String,
        label: String,
    },
    RemoveSetting {
        setting: String,
        value: String,
        label: String,
    },
    UpdatePack {
        kind: PackKind,
        id: String,
        label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub code: String,
    pub severity: PreflightSeverity,
    pub message: String,
    pub setting: Option<String>,
    pub fixes: Vec<PreflightFix>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    /// True iff there are zero `Blocker` issues.
    pub ok: bool,
    pub registry_url: String,
    pub registry_reachable: bool,
    pub issues: Vec<PreflightIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPackRequest {
    pub kind: PackKind,
    pub id: String,
    #[serde(default)]
    pub registry_url: Option<String>,
}
