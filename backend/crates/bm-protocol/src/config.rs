//! Global default configuration (embedded from repo `config.default.json`)
//! merged with per-machine overrides under `<store>/config.json`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Public defaults embedded at compile time from the repo root.
pub const DEFAULT_CONFIG_JSON: &str = include_str!("../../../../config.default.json");

/// Public defaults tracked in `config.default.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultConfig {
    pub release_repo: String,
    pub registry_url: String,
    #[serde(alias = "inductor_port")]
    pub conductor_port: u16,
    pub worker_port: u16,
}

/// Optional per-machine overrides stored in `<store>/config.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_url: Option<String>,
    #[serde(default, alias = "inductor_port", skip_serializing_if = "Option::is_none")]
    pub conductor_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_port: Option<u16>,
}

/// Effective configuration after merging defaults, `<store>/config.json`, and env.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedConfig {
    pub release_repo: String,
    pub registry_url: String,
    #[serde(alias = "inductor_port")]
    pub conductor_port: u16,
    pub worker_port: u16,
}

/// Parses the embedded `config.default.json`.
pub fn default_config() -> DefaultConfig {
    serde_json::from_str(DEFAULT_CONFIG_JSON).expect("embedded config.default.json must be valid")
}

/// Resolves config by layering `config.default.json` < `<store>/config.json` < env vars.
pub fn resolve_config(store_dir: Option<&Path>) -> Result<ResolvedConfig> {
    let base = default_config();
    let local = match store_dir {
        Some(dir) => load_store_config(dir)?,
        None => StoreConfig::default(),
    };
    let env_repo = std::env::var("BM_REPO")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let env_registry = std::env::var("STORYCAST_REGISTRY_URL")
        .ok()
        .filter(|v| !v.trim().is_empty());

    Ok(ResolvedConfig {
        release_repo: env_repo.or(local.release_repo).unwrap_or(base.release_repo),
        registry_url: env_registry
            .or(local.registry_url)
            .unwrap_or(base.registry_url),
        conductor_port: local.conductor_port.unwrap_or(base.conductor_port),
        worker_port: local.worker_port.unwrap_or(base.worker_port),
    })
}

fn load_store_config(store_dir: &Path) -> Result<StoreConfig> {
    let path = store_dir.join("config.json");
    if !path.exists() {
        return Ok(StoreConfig::default());
    }
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("bm-protocol-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn embedded_defaults_parse() {
        let cfg = default_config();
        assert_eq!(cfg.release_repo, "lhuthng/storycast");
        assert!(!cfg.registry_url.is_empty());
        assert_eq!(cfg.conductor_port, 9876);
        assert_eq!(cfg.worker_port, 9877);
    }

    #[test]
    fn local_store_config_overrides_defaults() {
        let dir = temp_dir("cfg");
        fs::write(
            dir.join("config.json"),
            r#"{"registry_url":"https://my.r2.example","worker_port":9999}"#,
        )
        .unwrap();
        let resolved = resolve_config(Some(&dir)).unwrap();
        assert_eq!(resolved.registry_url, "https://my.r2.example");
        assert_eq!(resolved.worker_port, 9999);
        assert_eq!(resolved.release_repo, default_config().release_repo);
        let _ = fs::remove_dir_all(&dir);
    }
}
