//! Shared Store (`STORYCAST_HOME` / `--home`) path resolution, decoupled from
//! individual workspace directories.

use std::path::{Path, PathBuf};

/// Paths inside a machine's shared Storycast Store (`~/.storycast/` by default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePaths {
    pub store_dir: PathBuf,
    pub library: PathBuf,
    pub origins: PathBuf,
}

impl StorePaths {
    /// Builds store paths rooted at `store_dir`.
    pub fn new(store_dir: impl Into<PathBuf>) -> Self {
        let store_dir = store_dir.into();
        let library = store_dir.join("library");
        let origins = store_dir.join("origins");
        Self {
            store_dir,
            library,
            origins,
        }
    }

    /// Resolves the default user Store directory: `STORYCAST_HOME` if set,
    /// otherwise `~/.storycast`.
    pub fn default_home() -> Option<PathBuf> {
        if let Ok(home) = std::env::var("STORYCAST_HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|h| PathBuf::from(h).join(".storycast"))
    }

    /// Resolves the `llm.json` path, preferring `<store>/llm.json` and falling
    /// back to `<store>/.bm/llm.json` for legacy repo layouts.
    pub fn llm_config(&self) -> PathBuf {
        let direct = self.store_dir.join("llm.json");
        if direct.exists() {
            return direct;
        }
        self.store_dir.join(".bm").join("llm.json")
    }

    /// Overrides the library path.
    pub fn with_library(mut self, library: impl Into<PathBuf>) -> Self {
        self.library = library.into();
        self
    }

    /// Overrides the origins path.
    pub fn with_origins(mut self, origins: impl Into<PathBuf>) -> Self {
        self.origins = origins.into();
        self
    }

    /// Resolves effective global config (`config.default.json` < `<store>/config.json` < env).
    pub fn config(&self) -> anyhow::Result<bm_protocol::ResolvedConfig> {
        bm_protocol::resolve_config(Some(&self.store_dir))
    }

    /// Convenience helper when CLI `--root` is used without `--home`.
    pub fn from_root_or_home(root: &Path, home: Option<&Path>) -> Self {
        Self::new(home.unwrap_or(root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_root_or_home_prefers_home() {
        let paths = StorePaths::from_root_or_home(Path::new("/work"), Some(Path::new("/ssd/store")));
        assert_eq!(paths.store_dir, PathBuf::from("/ssd/store"));
        assert_eq!(paths.library, PathBuf::from("/ssd/store/library"));
        assert_eq!(paths.origins, PathBuf::from("/ssd/store/origins"));
    }

    #[test]
    fn from_root_or_home_falls_back_to_root() {
        let paths = StorePaths::from_root_or_home(Path::new("/work"), None);
        assert_eq!(paths.store_dir, PathBuf::from("/work"));
        assert_eq!(paths.origins, PathBuf::from("/work/origins"));
    }
}
