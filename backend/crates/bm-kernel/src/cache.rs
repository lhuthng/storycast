//! A worker's blob cache: the store's layout under a size cap, evicted least
//! recently used (spec §13).

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tempfile::NamedTempFile;

use crate::keys::Hash32;
use crate::store::{BlobKind, BlobRef, Store};

/// Blobs under one root, in the store's layout, kept under `cap` bytes.
#[derive(Debug, Clone)]
pub struct Cache {
    store: Store,
    cap: u64,
}

impl Cache {
    /// The cache under `root`, allowed `cap` bytes.
    pub fn open(root: &Path, cap: u64) -> Cache {
        Cache {
            store: Store::open(root),
            cap,
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn cap(&self) -> u64 {
        self.cap
    }

    /// Whether the blob is there and hashes to its name. A hit counts as a use.
    pub fn holds(&self, kind: BlobKind, hash: &Hash32) -> Result<bool> {
        let path = self.store.path(kind, hash);
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(error).with_context(|| format!("reading the blob {}", path.display()))
            }
        };
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buf)
                .with_context(|| format!("reading the blob {}", path.display()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let digest = hasher.finalize();
        if digest.as_slice() != hash.as_bytes() {
            return Ok(false);
        }
        drop(file);
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .with_context(|| format!("touching {}", path.display()))?;
        file.set_modified(SystemTime::now())
            .with_context(|| format!("touching {}", path.display()))?;
        Ok(true)
    }

    /// Writes a blob over whatever is at its path.
    pub fn put(&self, kind: BlobKind, bytes: &[u8]) -> Result<BlobRef> {
        self.store.replace(kind, bytes)
    }

    /// Reads a blob arriving on the wire: exactly `size` bytes, verified
    /// against `hash`, written atomically over what was there.
    pub fn take(
        &self,
        kind: BlobKind,
        hash: &Hash32,
        size: u64,
        from: &mut impl Read,
    ) -> Result<BlobRef> {
        let path = self.store.path(kind, hash);
        let parent = path.parent().context("a blob path has a parent")?;
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        let mut file =
            NamedTempFile::new_in(parent).with_context(|| format!("writing {}", path.display()))?;
        let mut hasher = Sha256::new();
        let mut copied = 0u64;
        let mut buf = [0u8; 64 * 1024];
        while copied < size {
            let want = (size - copied).min(buf.len() as u64) as usize;
            let n = from.read(&mut buf[..want])?;
            if n == 0 {
                anyhow::bail!("a blob of {size} bytes ended after {copied}");
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            copied += n as u64;
        }
        let digest = hasher.finalize();
        let got: Hash32 = crate::hex::encode(digest.as_slice())
            .parse()
            .map_err(anyhow::Error::msg)?;
        if &got != hash {
            anyhow::bail!("a blob arrived as {got}, not {hash}");
        }
        file.persist(&path)
            .map_err(|e| anyhow::anyhow!("{}: {}", path.display(), e.error))?;
        Ok(BlobRef {
            kind,
            hash: *hash,
            size,
        })
    }

    /// The bytes the cache holds.
    pub fn used(&self) -> Result<u64> {
        let root = self.store.root();
        if !root.exists() {
            return Ok(0);
        }
        let mut paths = Vec::new();
        walk(root, &mut paths)?;
        let mut total = 0u64;
        for path in paths {
            total += fs::metadata(&path)
                .with_context(|| format!("reading {}", path.display()))?
                .len();
        }
        Ok(total)
    }

    /// Removes the least recently used blobs until the cache fits its cap,
    /// never one in `keep`. Returns the bytes removed.
    pub fn evict(&self, keep: &[(BlobKind, Hash32)]) -> Result<u64> {
        self.evict_under(self.cap, keep)
    }

    /// As `evict`, under a cap of the caller's choosing.
    pub fn evict_under(&self, cap: u64, keep: &[(BlobKind, Hash32)]) -> Result<u64> {
        let mut used = self.used()?;
        if used <= cap {
            return Ok(0);
        }
        let mut paths = Vec::new();
        walk(self.store.root(), &mut paths)?;
        let mut candidates = Vec::new();
        for path in paths {
            let Some(hash) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.parse::<Hash32>().ok())
            else {
                continue;
            };
            let Some(kind) = kind_of(&path) else {
                continue;
            };
            let metadata =
                fs::metadata(&path).with_context(|| format!("reading {}", path.display()))?;
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                .unwrap_or(Duration::ZERO);
            candidates.push((path, kind, hash, metadata.len(), modified));
        }
        candidates.sort_by(|a, b| a.4.cmp(&b.4).then_with(|| a.0.cmp(&b.0)));
        let mut removed = 0u64;
        for (path, kind, hash, size, _) in candidates {
            if used <= cap {
                break;
            }
            if keep.contains(&(kind, hash)) {
                continue;
            }
            fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
            used = used.saturating_sub(size);
            removed += size;
        }
        Ok(removed)
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("reading {}", path.display()))?;
        if file_type.is_dir() {
            walk(&path, out)?;
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn kind_of(path: &Path) -> Option<BlobKind> {
    let dir = path.parent()?.parent()?.file_name()?.to_str()?;
    [
        BlobKind::Text,
        BlobKind::Audio,
        BlobKind::Model,
        BlobKind::Bundle,
    ]
    .into_iter()
    .find(|kind| kind.dir() == dir)
}

#[cfg(test)]
mod tests;
