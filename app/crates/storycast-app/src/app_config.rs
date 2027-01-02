//! Persisted standalone desktop app configuration and recent workspaces.

use anyhow::{Context, Result};
use bm_protocol::{default_config, resolve_config, ResolvedConfig};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Preferred external editor for opening workspace scripts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEditor {
    #[default]
    Zed,
    VsCode,
    Custom(String),
}

impl ExternalEditor {
    pub fn command(&self) -> &str {
        match self {
            ExternalEditor::Zed => "zed",
            ExternalEditor::VsCode => "code",
            ExternalEditor::Custom(cmd) => cmd.as_str(),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            ExternalEditor::Zed => "Zed",
            ExternalEditor::VsCode => "VS Code",
            ExternalEditor::Custom(cmd) => cmd.as_str(),
        }
    }
}

/// Recent workspace entry tracked by the desktop app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentWorkspace {
    pub name: String,
    pub title: String,
    pub descriptor_path: PathBuf,
    pub dir: PathBuf,
}

/// Saved remote Conductor endpoint (direct URL or SSH-tunneled).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RemoteConductor {
    pub name: String,
    pub url: String,
    pub token: String,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub ssh_key: Option<String>,
    #[serde(default)]
    pub remote_port: Option<u16>,
    #[serde(default)]
    pub remote_workspace: Option<String>,
}

/// Desktop app preferences stored in `<store_dir>/app.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub store_dir: PathBuf,
    pub registry_url: Option<String>,
    pub editor: ExternalEditor,
    pub keep_awake: bool,
    pub sidebar_open: bool,
    pub recent_workspaces: Vec<RecentWorkspace>,
    pub remote_conductors: Vec<RemoteConductor>,
    #[serde(default)]
    pub chatterbox_backend: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let store_dir = default_store_dir();
        Self {
            store_dir,
            registry_url: None,
            editor: ExternalEditor::default(),
            keep_awake: false,
            sidebar_open: true,
            recent_workspaces: Vec::new(),
            remote_conductors: Vec::new(),
            chatterbox_backend: None,
        }
    }
}

impl AppConfig {
    /// Loads `app.json` from the default store directory, returning defaults if absent.
    pub fn load_default() -> Self {
        let path = Self::config_path(&default_store_dir());
        Self::load_from(&path).unwrap_or_default()
    }

    pub fn config_path(store_dir: &Path) -> PathBuf {
        store_dir.join("app.json")
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let text =
            fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
        let text = serde_json::to_string_pretty(self)?;
        fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, path).with_context(|| format!("placing {}", path.display()))?;
        Ok(())
    }

    pub fn save_default(&self) -> Result<()> {
        self.save_to(&Self::config_path(&default_store_dir()))
    }

    /// Resolves effective registry/release/port settings layering `config.default.json`
    /// with `<store_dir>/config.json` and any app-level `registry_url` override.
    pub fn resolved_config(&self) -> ResolvedConfig {
        let mut cfg = resolve_config(Some(&self.store_dir)).unwrap_or_else(|_| {
            let d = default_config();
            ResolvedConfig {
                release_repo: d.release_repo,
                registry_url: d.registry_url,
                conductor_port: d.conductor_port,
                worker_port: d.worker_port,
            }
        });
        if let Some(url) = &self.registry_url {
            if !url.trim().is_empty() {
                cfg.registry_url = url.clone();
            }
        }
        cfg
    }

    /// Inserts or promotes a workspace descriptor to the top of `recent_workspaces`.
    #[allow(dead_code)]
    pub fn add_workspace(&mut self, entry: RecentWorkspace) {
        self.recent_workspaces
            .retain(|w| w.descriptor_path != entry.descriptor_path);
        self.recent_workspaces.insert(0, entry);
        self.recent_workspaces.truncate(32);
    }

    #[allow(dead_code)]
    pub fn remove_workspace(&mut self, descriptor_path: &Path) {
        self.recent_workspaces
            .retain(|w| w.descriptor_path != descriptor_path);
    }

    /// Inserts or replaces a remote Conductor by name.
    pub fn upsert_remote(&mut self, entry: RemoteConductor) {
        self.remote_conductors.retain(|r| r.name != entry.name);
        self.remote_conductors.insert(0, entry);
    }

    pub fn remove_remote(&mut self, name: &str) {
        self.remote_conductors.retain(|r| r.name != name);
    }
}

/// Default shared resource root (`$STORYCAST_HOME` or `~/.storycast`).
pub fn default_store_dir() -> PathBuf {
    if let Ok(home) = std::env::var("STORYCAST_HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".storycast")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("storycast-app-cfg-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn config_round_trip_and_recent_dedupe() {
        let dir = temp_dir("rt");
        let path = dir.join("app.json");
        let mut cfg = AppConfig {
            store_dir: dir.clone(),
            registry_url: Some("https://r2.example.invalid".to_owned()),
            editor: ExternalEditor::VsCode,
            keep_awake: true,
            sidebar_open: false,
            recent_workspaces: Vec::new(),
            remote_conductors: Vec::new(),
            chatterbox_backend: None,
        };
        let ws = RecentWorkspace {
            name: "demo".to_owned(),
            title: "Demo Book".to_owned(),
            descriptor_path: dir.join("demo.storycast"),
            dir: dir.clone(),
        };
        cfg.add_workspace(ws.clone());
        cfg.add_workspace(ws.clone());
        assert_eq!(cfg.recent_workspaces.len(), 1);
        cfg.save_to(&path).unwrap();

        let loaded = AppConfig::load_from(&path).unwrap();
        assert_eq!(loaded, cfg);
        assert_eq!(
            loaded.resolved_config().registry_url,
            "https://r2.example.invalid"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_conductors_round_trip_and_missing_field_defaults() {
        let dir = temp_dir("remote");
        let path = dir.join("app.json");
        let mut cfg = AppConfig {
            store_dir: dir.clone(),
            ..AppConfig::default()
        };
        let entry = RemoteConductor {
            name: "gpu".to_owned(),
            url: "http://130.61.42.68:9876".to_owned(),
            token: "secret".to_owned(),
            ssh_host: Some("ubuntu@130.61.42.68".to_owned()),
            ssh_key: Some("~/.ssh/id_ed25519".to_owned()),
            remote_port: Some(9876),
            remote_workspace: Some("~/.storycast/workspaces/demo".to_owned()),
        };
        cfg.upsert_remote(entry.clone());
        cfg.save_to(&path).unwrap();

        let loaded = AppConfig::load_from(&path).unwrap();
        assert_eq!(loaded, cfg);
        assert_eq!(loaded.remote_conductors, vec![entry.clone()]);

        let mut updated = entry.clone();
        updated.token = "rotated".to_owned();
        cfg.upsert_remote(updated);
        assert_eq!(cfg.remote_conductors.len(), 1);
        assert_eq!(cfg.remote_conductors[0].token, "rotated");

        cfg.remove_remote("gpu");
        assert!(cfg.remote_conductors.is_empty());

        // Older app.json payloads predating remote_conductors still parse.
        let legacy = r#"{
            "store_dir": "/tmp/store",
            "registry_url": null,
            "editor": "zed",
            "keep_awake": false,
            "sidebar_open": true,
            "recent_workspaces": []
        }"#;
        let parsed: AppConfig = serde_json::from_str(legacy).unwrap();
        assert!(parsed.remote_conductors.is_empty());

        // Remote conductors saved before remote_workspace existed still parse.
        let legacy_remote = r#"{
            "store_dir": "/tmp/store",
            "registry_url": null,
            "editor": "zed",
            "keep_awake": false,
            "sidebar_open": true,
            "recent_workspaces": [],
            "remote_conductors": [{
                "name": "gpu",
                "url": "http://130.61.42.68:9876",
                "token": "secret",
                "ssh_host": "ubuntu@130.61.42.68",
                "ssh_key": "~/.ssh/id_ed25519",
                "remote_port": 9876
            }]
        }"#;
        let parsed_remote: AppConfig = serde_json::from_str(legacy_remote).unwrap();
        assert_eq!(parsed_remote.remote_conductors.len(), 1);
        assert_eq!(parsed_remote.remote_conductors[0].remote_workspace, None);
        let _ = fs::remove_dir_all(&dir);
    }
}
