//! Workspace reset: clear a workspace's record, store and outputs, optionally keeping cast or crawl.

use super::*;
use crate::contracts::blob_refs;
use crate::keys::Hash32;
use crate::ledger::{ArtifactRecord, Ledger, LogKind, Status};
use crate::store::{BlobKind, Store};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeSet;

const CRAWL_CONTRACTS: [&str; 5] = ["Book", "RawPage", "CrawlResult", "SourceText", "ChapterText"];

/// Which artifacts a reset carries into the fresh workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResetOptions {
    pub keep_cast: bool,
    pub keep_crawl: bool,
}

/// What a reset did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResetSummary {
    pub workspace: String,
    pub keep_cast: bool,
    pub keep_crawl: bool,
    pub kept_cast: usize,
    pub kept_crawl: usize,
    pub kept_records: usize,
    pub kept_blobs: usize,
    pub removed: Vec<String>,
}

struct KeptRecord {
    record: ArtifactRecord,
    artifact_bytes: Vec<u8>,
    blobs: Vec<(BlobKind, Vec<u8>)>,
}

/// Resets workspace `name` under `root`, refusing when a live conductor holds its lock.
pub fn reset(root: &Path, name: &str, options: ResetOptions) -> Result<ResetSummary> {
    check_name(name)?;
    let dir = path(root, name);
    if !dir.is_dir() {
        bail!("no workspace at {}", dir.display());
    }
    let mut removed = Vec::new();
    if clear_lock(&dir)? {
        removed.push(bm_protocol::ConductorLock::CONDUCTOR_LOCK_FILE.to_owned());
    }
    let ws = Workspace::open_dir(&dir)?;
    let mut wanted: Vec<&str> = Vec::new();
    if options.keep_cast {
        wanted.push("Cast");
    }
    if options.keep_crawl {
        wanted.extend(CRAWL_CONTRACTS);
    }
    let picked = pick_records(ws.ledger(), &wanted);
    let kept_cast = picked.iter().filter(|r| r.contract == "Cast").count();
    let kept_crawl = picked
        .iter()
        .filter(|r| CRAWL_CONTRACTS.contains(&r.contract.as_str()))
        .count();
    let store = ws.store().clone();
    let mut kept = Vec::with_capacity(picked.len());
    let mut seen: BTreeSet<(&'static str, Hash32)> = BTreeSet::new();
    for record in picked {
        let artifact_bytes = store
            .get(BlobKind::Text, &record.hash)
            .with_context(|| format!("reading {} artifact blob {}", record.contract, record.hash))?;
        seen.insert((BlobKind::Text.dir(), record.hash));
        let value: Value = serde_json::from_slice(&artifact_bytes)
            .with_context(|| format!("parsing {} artifact blob {}", record.contract, record.hash))?;
        let mut refs = Vec::new();
        blob_refs(&value, &mut refs);
        let mut blobs = Vec::new();
        for blob in refs {
            if !seen.insert((blob.kind.dir(), blob.hash)) {
                continue;
            }
            let bytes = store.get(blob.kind, &blob.hash).with_context(|| {
                format!("reading referenced {} blob {}", blob.kind.dir(), blob.hash)
            })?;
            blobs.push((blob.kind, bytes));
        }
        kept.push(KeptRecord {
            record,
            artifact_bytes,
            blobs,
        });
    }
    let kept_records = kept.len();
    let kept_blobs = seen.len();
    let mut settings = ws.settings().clone();
    settings.set("takes.salts", json!({}))?;
    settings.set("takes.pinned", json!({}))?;
    drop(ws);
    for entry in ["ledger.jsonl", "store", "output", "logs"] {
        let target = dir.join(entry);
        if !target.exists() {
            continue;
        }
        if target.is_dir() {
            fs::remove_dir_all(&target)
                .with_context(|| format!("removing {}", target.display()))?;
        } else {
            fs::remove_file(&target)
                .with_context(|| format!("removing {}", target.display()))?;
        }
        removed.push(entry.to_owned());
    }
    let settings_path = dir.join("settings.json");
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&settings.to_json())?,
    )
    .with_context(|| format!("writing {}", settings_path.display()))?;
    if !kept.is_empty() {
        let new_store = Store::open(&dir.join("store"));
        let mut ledger = Ledger::open(&dir.join("ledger.jsonl"))?;
        for item in kept {
            new_store.put(BlobKind::Text, &item.artifact_bytes)?;
            for (kind, bytes) in item.blobs {
                new_store.put(kind, &bytes)?;
            }
            ledger.append(LogKind::Artifact {
                record: item.record,
            })?;
        }
    }
    Ok(ResetSummary {
        workspace: name.to_owned(),
        keep_cast: options.keep_cast,
        keep_crawl: options.keep_crawl,
        kept_cast,
        kept_crawl,
        kept_records,
        kept_blobs,
        removed,
    })
}

fn pick_records(ledger: &Ledger, wanted: &[&str]) -> Vec<ArtifactRecord> {
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    let mut picked: Vec<ArtifactRecord> = Vec::new();
    for event in ledger.events().iter().rev() {
        let LogKind::Artifact { record } = &event.kind else {
            continue;
        };
        if record.status != Status::Accepted || !wanted.contains(&record.contract.as_str()) {
            continue;
        }
        if seen.insert((record.contract.clone(), record.unit)) {
            picked.push(record.clone());
        }
    }
    picked.reverse();
    picked
}

fn clear_lock(dir: &Path) -> Result<bool> {
    let lock_path = dir.join(bm_protocol::ConductorLock::CONDUCTOR_LOCK_FILE);
    if !lock_path.exists() {
        return Ok(false);
    }
    if let Ok(lock) = bm_protocol::ConductorLock::read(dir) {
        if pid_alive(lock.pid) {
            bail!(
                "workspace {} is held by a live conductor (pid {}, port {}, .conductor.lock); stop it before resetting",
                dir.display(),
                lock.pid,
                lock.port
            );
        }
    }
    fs::remove_file(&lock_path)
        .with_context(|| format!("removing stale {}", lock_path.display()))?;
    Ok(true)
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

#[cfg(test)]
mod tests;
