//! Registry catalog DTOs shared by the R2 client and the UI: pack kinds,
//! merge statuses, catalog entries, the root index, and merged local/remote packs.

use serde::{Deserialize, Serialize};

/// The five pack families published to the R2 registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackKind {
    Voices,
    Packs,
    Scripts,
    Adapters,
    Engines,
}

impl PackKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PackKind::Voices => "voices",
            PackKind::Packs => "packs",
            PackKind::Scripts => "scripts",
            PackKind::Adapters => "adapters",
            PackKind::Engines => "engines",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "voices" => Some(PackKind::Voices),
            "packs" => Some(PackKind::Packs),
            "scripts" => Some(PackKind::Scripts),
            "adapters" => Some(PackKind::Adapters),
            "engines" => Some(PackKind::Engines),
            _ => None,
        }
    }
}

/// One file inside a published pack, addressed by its SHA-256 blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// The manifest served at `<registry_url>/<kind>/<id>/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackManifest {
    pub id: String,
    pub kind: PackKind,
    pub version: String,
    pub files: Vec<PackFile>,
}

/// How a local store's pack relates to the remote registry entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackStatus {
    Installed,
    UpdateAvailable,
    RemoteOnly,
    LocalOnly,
    LocalModified,
}

/// One pack listed in the root `index.json` catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub kind: PackKind,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub covers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<String>,
    #[serde(default)]
    pub item_count: u64,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub manifest_hash: String,
    #[serde(default)]
    pub updated_at: String,
}

/// The root catalog served at `<registry_url>/index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RegistryIndex {
    #[serde(default)]
    pub packs: Vec<CatalogEntry>,
}

/// A catalog entry paired with its local merge status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedPack {
    #[serde(flatten)]
    pub entry: CatalogEntry,
    pub status: PackStatus,
}

#[cfg(test)]
mod tests;
