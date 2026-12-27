//! Staging local store packs into an R2-ready layout: content-addressed
//! blobs, per-pack `manifest.json`, and the root `index.json`.

use anyhow::{bail, Result};
use bm_protocol::{CatalogEntry, PackFile, PackManifest};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageReport {
    pub packs: usize,
    pub blobs_written: usize,
    pub blobs_reused: usize,
    pub total_bytes: u64,
}

pub(super) const HEAVY_ENGINE_DIRS: &[&str] = &[
    "models",
    "runtime",
    "venv",
    ".venv",
    "node_modules",
    "target",
    "__pycache__",
];

pub fn stage_store(store_dir: &Path, out_dir: &Path, kinds: &[PackKind]) -> Result<StageReport> {
    let wanted: Vec<PackKind> = if kinds.is_empty() {
        vec![
            PackKind::Voices,
            PackKind::Packs,
            PackKind::Scripts,
            PackKind::Adapters,
            PackKind::Engines,
        ]
    } else {
        kinds.to_vec()
    };
    let blobs_dir = out_dir.join("blobs");
    fs::create_dir_all(&blobs_dir)
        .with_context(|| format!("creating {}", blobs_dir.display()))?;
    let mut report = StageReport {
        packs: 0,
        blobs_written: 0,
        blobs_reused: 0,
        total_bytes: 0,
    };
    let mut index = RegistryIndex::default();
    let mut staged_ids: BTreeMap<PackKind, BTreeSet<String>> = BTreeMap::new();
    for mut entry in scan_store(store_dir)? {
        if !wanted.contains(&entry.kind) {
            continue;
        }
        let dir = pack_dir(store_dir, &entry)?;
        let rels = collect_pack_files(&dir, entry.kind)?;
        let mut files = Vec::with_capacity(rels.len());
        let mut pack_bytes = 0u64;
        for rel in rels {
            let bytes = fs::read(dir.join(&rel))
                .with_context(|| format!("reading {}", dir.join(&rel).display()))?;
            let size = bytes.len() as u64;
            let hash = sha256(&bytes).to_string();
            let blob_path = blobs_dir.join(&hash);
            let reused = fs::read(&blob_path)
                .map(|existing| sha256(&existing).to_string() == hash)
                .unwrap_or(false);
            if reused {
                report.blobs_reused += 1;
            } else {
                write_atomic(&blob_path, &bytes)?;
                report.blobs_written += 1;
            }
            pack_bytes += size;
            files.push(PackFile {
                path: rel,
                size,
                sha256: hash,
            });
        }
        let manifest = PackManifest {
            id: entry.id.clone(),
            kind: entry.kind,
            version: entry.version.clone(),
            files,
        };
        let manifest_dir = out_dir.join(entry.kind.as_str()).join(&entry.id);
        let mut body = serde_json::to_vec_pretty(&manifest)?;
        body.push(b'\n');
        write_atomic(&manifest_dir.join("manifest.json"), &body)?;
        staged_ids
            .entry(entry.kind)
            .or_default()
            .insert(entry.id.clone());
        entry.total_bytes = pack_bytes;
        report.packs += 1;
        report.total_bytes += pack_bytes;
        index.packs.push(entry);
    }
    prune_stale_manifests(out_dir, &wanted, &staged_ids)?;
    let mut body = serde_json::to_vec_pretty(&index)?;
    body.push(b'\n');
    write_atomic(&out_dir.join("index.json"), &body)?;
    Ok(report)
}

fn pack_dir(store_dir: &Path, entry: &CatalogEntry) -> Result<PathBuf> {
    let dir = match entry.kind {
        PackKind::Scripts => store_dir
            .join("library")
            .join("scripts")
            .join(&entry.id)
            .join(&entry.version),
        kind => store_dir
            .join("origins")
            .join(kind.as_str())
            .join(&entry.id),
    };
    if !dir.is_dir() {
        bail!("pack directory missing: {}", dir.display());
    }
    Ok(dir)
}

fn prune_stale_manifests(
    out_dir: &Path,
    wanted: &[PackKind],
    staged: &BTreeMap<PackKind, BTreeSet<String>>,
) -> Result<()> {
    for kind in wanted {
        let kind_dir = out_dir.join(kind.as_str());
        let entries = match fs::read_dir(&kind_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("listing {}", kind_dir.display()))
            }
        };
        let keep = staged.get(kind);
        for entry in entries {
            let entry = entry.with_context(|| format!("listing {}", kind_dir.display()))?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            if keep.is_some_and(|ids| ids.contains(&id)) {
                continue;
            }
            let manifest = entry.path().join("manifest.json");
            if manifest.is_file() {
                fs::remove_file(&manifest)
                    .with_context(|| format!("removing {}", manifest.display()))?;
            }
            if fs::read_dir(entry.path())?.next().is_none() {
                fs::remove_dir(entry.path())
                    .with_context(|| format!("removing {}", entry.path().display()))?;
            }
        }
    }
    Ok(())
}

pub(super) fn collect_pack_files(dir: &Path, kind: PackKind) -> Result<Vec<String>> {
    let mut rels = Vec::new();
    collect_files(dir, "", kind, &mut rels)?;
    rels.sort();
    Ok(rels)
}

fn collect_files(
    dir: &Path,
    prefix: &str,
    kind: PackKind,
    out: &mut Vec<String>,
) -> Result<()> {
    let mut entries = fs::read_dir(dir)
        .with_context(|| format!("listing {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if kind == PackKind::Engines && is_heavy_dir(&name) {
                continue;
            }
            collect_files(&entry.path(), &format!("{prefix}{name}/"), kind, out)?;
        } else if file_type.is_file() {
            out.push(format!("{prefix}{name}"));
        }
    }
    Ok(())
}

pub(super) fn is_heavy_dir(name: &str) -> bool {
    HEAVY_ENGINE_DIRS.contains(&name)
}
