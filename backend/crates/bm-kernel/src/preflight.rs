//! Conductor resource preflight: verifies every pack a workspace references
//! (plus its engine worker) so a run never starts against missing resources.

use std::collections::BTreeMap;
use std::path::Path;

use bm_protocol::{
    PackKind, PackStatus, PreflightFix, PreflightIssue, PreflightReport, PreflightSeverity,
    RegistryIndex,
};
use serde_json::Value;

use crate::registry::{merge_index, scan_store, Registry};
use crate::settings::Settings;
use crate::workspace::Workspace;

// Script packages that ship with the app rather than being installed from the CDN.
const BUILTIN_SCRIPTS: &[&str] = &["core", "storya", "relibrary"];

struct ResourceRef {
    kind: PackKind,
    id: String,
    setting: String,
    removable: bool,
}

/// Checks every resource referenced in `ws.settings()` against the local store
/// and the registry catalog, returning a report the UI and run gate can act on.
pub fn check_workspace(
    ws: &Workspace,
    store_dir: &Path,
    registry_url: &str,
    connected_capabilities: &[String],
) -> PreflightReport {
    let settings = ws.settings();
    let refs = referenced(settings);
    let local = scan_store(store_dir).unwrap_or_default();
    let registry = Registry::new(store_dir, registry_url);
    let (index, reachable) = match registry.fetch_index_with_meta() {
        Ok(fetched) => (fetched.index, !fetched.offline),
        Err(_) => (RegistryIndex::default(), false),
    };
    let merged = merge_index(&index, &local);
    let statuses: BTreeMap<(PackKind, String), PackStatus> = merged
        .iter()
        .map(|pack| ((pack.entry.kind, pack.entry.id.clone()), pack.status))
        .collect();

    let mut issues = Vec::new();
    if !reachable {
        issues.push(PreflightIssue {
            code: "registry_unreachable".to_owned(),
            severity: PreflightSeverity::Info,
            message: format!("Registry {registry_url} is unreachable; using cached catalog where available."),
            setting: None,
            fixes: Vec::new(),
        });
    }

    for r in refs.values() {
        let installed = local
            .iter()
            .any(|entry| entry.kind == r.kind && entry.id == r.id);
        let remote = index
            .packs
            .iter()
            .find(|entry| entry.kind == r.kind && entry.id == r.id);
        if !installed {
            let mut fixes = Vec::new();
            if remote.is_some() {
                fixes.push(PreflightFix::InstallPack {
                    kind: r.kind,
                    id: r.id.clone(),
                    label: "Install from CDN".to_owned(),
                });
            }
            if r.removable {
                fixes.push(PreflightFix::RemoveSetting {
                    setting: r.setting.clone(),
                    value: r.id.clone(),
                    label: "Remove".to_owned(),
                });
            }
            let (code, message) = if remote.is_some() {
                (
                    "missing_pack",
                    format!(
                        "{} pack '{}' is required by {} but is not installed.",
                        r.kind.as_str(),
                        r.id,
                        r.setting
                    ),
                )
            } else {
                (
                    "unknown_pack",
                    format!(
                        "{} pack '{}' named by {} is unknown locally and in the registry.",
                        r.kind.as_str(),
                        r.id,
                        r.setting
                    ),
                )
            };
            issues.push(PreflightIssue {
                code: code.to_owned(),
                severity: PreflightSeverity::Blocker,
                message,
                setting: Some(r.setting.clone()),
                fixes,
            });
            continue;
        }
        let update_available = statuses
            .get(&(r.kind, r.id.clone()))
            .is_some_and(|status| *status == PackStatus::UpdateAvailable);
        if update_available {
            let version = remote.map(|entry| entry.version.as_str()).unwrap_or("");
            issues.push(PreflightIssue {
                code: "pack_update".to_owned(),
                severity: PreflightSeverity::Warning,
                message: format!(
                    "{} pack '{}' has an update available ({version}).",
                    r.kind.as_str(),
                    r.id
                ),
                setting: Some(r.setting.clone()),
                fixes: vec![PreflightFix::UpdatePack {
                    kind: r.kind,
                    id: r.id.clone(),
                    label: "Update".to_owned(),
                }],
            });
        }
    }

    if !connected_capabilities.is_empty() {
        if let Some(engine) = list_setting(settings, "models.engine").into_iter().next() {
            let want = format!("tts:{engine}");
            if !connected_capabilities.iter().any(|cap| cap == &want) {
                issues.push(PreflightIssue {
                    code: "no_engine_worker".to_owned(),
                    severity: PreflightSeverity::Warning,
                    message: format!(
                        "No connected worker advertises '{want}' for engine '{engine}'."
                    ),
                    setting: Some("models.engine".to_owned()),
                    fixes: Vec::new(),
                });
            }
        }
    }

    let ok = !issues
        .iter()
        .any(|issue| issue.severity == PreflightSeverity::Blocker);
    PreflightReport {
        ok,
        registry_url: registry_url.to_owned(),
        registry_reachable: reachable,
        issues,
    }
}

fn referenced(settings: &Settings) -> BTreeMap<(PackKind, String), ResourceRef> {
    let mut refs: BTreeMap<(PackKind, String), ResourceRef> = BTreeMap::new();
    let mut push = |kind: PackKind, id: String, setting: &str, removable: bool| {
        refs.entry((kind, id.clone())).or_insert_with(|| ResourceRef {
            kind,
            id,
            setting: setting.to_owned(),
            removable,
        });
    };
    for id in list_setting(settings, "sound.packs") {
        push(PackKind::Packs, id, "sound.packs", true);
    }
    for id in list_setting(settings, "casting.voice_packs") {
        push(PackKind::Voices, id, "casting.voice_packs", true);
    }
    let adapters = list_setting(settings, "language.adapter");
    let adapter_setting = if adapters.is_empty() {
        "language.target"
    } else {
        "language.adapter"
    };
    let adapter_ids = if adapters.is_empty() {
        list_setting(settings, "language.target")
    } else {
        adapters
    };
    for id in adapter_ids {
        push(PackKind::Adapters, id, adapter_setting, true);
    }
    for id in list_setting(settings, "models.engine") {
        push(PackKind::Engines, id, "models.engine", false);
    }
    for id in list_setting(settings, "crawl.crawler") {
        if !BUILTIN_SCRIPTS.contains(&id.as_str()) {
            push(PackKind::Scripts, id, "crawl.crawler", false);
        }
    }
    refs
}

fn list_setting(settings: &Settings, path: &str) -> Vec<String> {
    match settings.get(path) {
        Some(Value::Array(items)) => items.iter().filter_map(value_string).collect(),
        Some(value) => value_string(value).into_iter().collect(),
        None => Vec::new(),
    }
}

fn value_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests;
