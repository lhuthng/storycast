//! Installing remote packs: fetching manifests, downloading and verifying
//! content-addressed blobs, and committing them into the local store.

use anyhow::{bail, Result};
use bm_protocol::PackManifest;
use serde::{Deserialize, Serialize};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallReport {
    pub id: String,
    pub kind: PackKind,
    pub version: String,
    pub downloaded: usize,
    pub reused: usize,
    pub total_bytes: u64,
    pub dest: PathBuf,
}

impl Registry {
    /// The manifest URL for one pack: `<registry_url>/<kind>/<id>/manifest.json`.
    pub fn manifest_url(&self, kind: PackKind, id: &str) -> String {
        format!(
            "{}/{}/{}/manifest.json",
            self.registry_url(),
            kind.as_str(),
            id
        )
    }

    pub fn fetch_manifest(&self, kind: PackKind, id: &str) -> Result<PackManifest> {
        let url = self.manifest_url(kind, id);
        let response = self
            .client
            .get(&url)
            .send()
            .with_context(|| format!("fetching manifest {url}"))?;
        if !response.status().is_success() {
            bail!("{url} answered {}", response.status());
        }
        let bytes = response
            .bytes()
            .with_context(|| format!("reading manifest {url}"))?;
        serde_json::from_slice(&bytes).with_context(|| format!("parsing manifest {url}"))
    }

    pub fn install_pack(&self, kind: PackKind, id: &str) -> Result<InstallReport> {
        validate_segment(id, "pack id")?;
        let manifest = self.fetch_manifest(kind, id)?;
        if manifest.kind != kind || manifest.id != id {
            bail!(
                "manifest at {} names {}/{}",
                self.manifest_url(kind, id),
                manifest.kind.as_str(),
                manifest.id
            );
        }
        validate_segment(&manifest.version, "version")?;
        for file in &manifest.files {
            validate_path(&file.path)?;
        }
        let dest = match kind {
            PackKind::Scripts => self
                .store_dir
                .join("library")
                .join("scripts")
                .join(id)
                .join(&manifest.version),
            _ => self
                .store_dir
                .join("origins")
                .join(kind.as_str())
                .join(id),
        };
        let parent = dest.parent().context("pack destination has a parent")?;
        fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        // Verified files land here first so a failed download never touches dest.
        let staging = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(parent)
            .with_context(|| format!("creating staging dir in {}", parent.display()))?;
        let mut report = InstallReport {
            id: id.to_owned(),
            kind,
            version: manifest.version.clone(),
            downloaded: 0,
            reused: 0,
            total_bytes: 0,
            dest: dest.clone(),
        };
        for file in &manifest.files {
            report.total_bytes += file.size;
            let staged = join_posix(staging.path(), &file.path);
            let existing = join_posix(&dest, &file.path);
            if let Ok(bytes) = fs::read(&existing) {
                if sha256(&bytes).to_string() == file.sha256 {
                    write_atomic(&staged, &bytes)?;
                    report.reused += 1;
                    continue;
                }
            }
            let url = format!("{}/blobs/{}", self.registry_url(), file.sha256);
            let response = self
                .client
                .get(&url)
                .send()
                .with_context(|| format!("fetching blob {url}"))?;
            if !response.status().is_success() {
                bail!("{url} answered {}", response.status());
            }
            let bytes = response
                .bytes()
                .with_context(|| format!("reading blob {url}"))?;
            let got = sha256(&bytes).to_string();
            if got != file.sha256 {
                bail!("blob {url} arrived as {got}, not {}", file.sha256);
            }
            write_atomic(&staged, &bytes)?;
            report.downloaded += 1;
        }
        fs::create_dir_all(&dest)
            .with_context(|| format!("creating {}", dest.display()))?;
        for file in &manifest.files {
            let staged = join_posix(staging.path(), &file.path);
            let target = join_posix(&dest, &file.path);
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            if target.exists() {
                fs::remove_file(&target)
                    .with_context(|| format!("removing {}", target.display()))?;
            }
            fs::rename(&staged, &target)
                .with_context(|| format!("moving {} into place", file.path))?;
        }
        let keep: BTreeSet<String> = manifest.files.iter().map(|f| f.path.clone()).collect();
        prune_managed(&dest, "", &keep, kind)?;
        Ok(report)
    }
}

fn validate_segment(value: &str, what: &str) -> Result<()> {
    let ok = !value.is_empty()
        && !value.starts_with('.')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        bail!("{what} {value:?} is not a name: use letters, digits, '-', '_' and '.'")
    }
}

fn validate_path(path: &str) -> Result<()> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        bail!("unsafe pack file path {path:?}");
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            bail!("unsafe pack file path {path:?}");
        }
    }
    Ok(())
}

fn join_posix(base: &Path, rel: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
    }
    path
}

fn prune_managed(dir: &Path, prefix: &str, keep: &BTreeSet<String>, kind: PackKind) -> Result<bool> {
    let mut empty = true;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error).with_context(|| format!("listing {}", dir.display())),
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("listing {}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            empty = false;
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if kind == PackKind::Engines && bundle::is_heavy_dir(&name) {
                empty = false;
                continue;
            }
            let child_prefix = format!("{prefix}{name}/");
            if prune_managed(&entry.path(), &child_prefix, keep, kind)? {
                fs::remove_dir(entry.path())
                    .with_context(|| format!("removing {}", entry.path().display()))?;
            } else {
                empty = false;
            }
        } else if file_type.is_file() {
            let rel = format!("{prefix}{name}");
            if keep.contains(&rel) {
                empty = false;
            } else {
                fs::remove_file(entry.path())
                    .with_context(|| format!("removing {}", entry.path().display()))?;
            }
        } else {
            empty = false;
        }
    }
    Ok(empty)
}
