//! Self-describing `.storycast` workspace descriptor opened by the desktop app.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Current descriptor schema version.
pub const DESCRIPTOR_VERSION: u32 = 1;
/// File extension for workspace descriptors.
pub const DESCRIPTOR_EXT: &str = "storycast";

/// Where the workspace and its conductor live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkspaceLocation {
    /// Co-located on the local filesystem; `"."` when stored inside the workspace dir.
    Local { path: String },
    /// Hosted on a remote conductor (v2).
    Remote {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pin: Option<String>,
    },
}

/// Metadata stored in `<name>.storycast`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDescriptor {
    pub version: u32,
    pub name: String,
    pub title: String,
    pub location: WorkspaceLocation,
}

impl WorkspaceDescriptor {
    /// Creates a local descriptor meant to live inside the workspace folder itself.
    pub fn local(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            version: DESCRIPTOR_VERSION,
            name: name.into(),
            title: title.into(),
            location: WorkspaceLocation::Local {
                path: ".".to_owned(),
            },
        }
    }

    /// Reads and validates a `.storycast` descriptor file.
    pub fn read(path: &Path) -> Result<Self> {
        let text =
            fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let desc: Self =
            serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        if desc.version != DESCRIPTOR_VERSION {
            bail!(
                "unsupported descriptor version {} in {} (expected {DESCRIPTOR_VERSION})",
                desc.version,
                path.display()
            );
        }
        if desc.name.trim().is_empty() {
            bail!("descriptor {} has an empty workspace name", path.display());
        }
        Ok(desc)
    }

    /// Writes the descriptor atomically as pretty JSON.
    pub fn write(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension(format!("{DESCRIPTOR_EXT}.tmp-{}", std::process::id()));
        fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, path).with_context(|| format!("placing {}", path.display()))?;
        Ok(())
    }

    /// Resolves the workspace directory on disk for a `Local` descriptor relative
    /// to the descriptor file's own parent directory.
    pub fn resolve_local_dir(&self, descriptor_file: &Path) -> Option<PathBuf> {
        let WorkspaceLocation::Local { path } = &self.location else {
            return None;
        };
        let p = Path::new(path);
        if p.is_absolute() {
            Some(p.to_path_buf())
        } else {
            let base = descriptor_file.parent().unwrap_or_else(|| Path::new("."));
            if path == "." {
                Some(base.to_path_buf())
            } else {
                Some(base.join(p))
            }
        }
    }
}

/// Finds the first `*.storycast` descriptor inside a workspace directory.
pub fn find_descriptor(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(DESCRIPTOR_EXT))
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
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
        let dir = std::env::temp_dir().join(format!("bm-protocol-desc-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn round_trip_local_descriptor() {
        let dir = temp_dir("rt");
        let file = dir.join("novel.storycast");
        let desc = WorkspaceDescriptor::local("novel", "My Novel");
        desc.write(&file).unwrap();
        let loaded = WorkspaceDescriptor::read(&file).unwrap();
        assert_eq!(loaded, desc);
        assert_eq!(loaded.resolve_local_dir(&file).as_deref(), Some(dir.as_path()));
        assert_eq!(find_descriptor(&dir).as_deref(), Some(file.as_path()));
        let _ = fs::remove_dir_all(&dir);
    }
}
