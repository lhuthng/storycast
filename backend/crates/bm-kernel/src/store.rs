//! The content-addressed store: blobs by hash, laid out the same on the conductor and in a worker cache.

use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

use crate::keys::{sha256, Hash32};

/// What a blob is; the numbers are the wire framing's kind byte (spec §13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlobKind {
    Text = 1,
    Audio = 2,
    Model = 3,
    Bundle = 4,
    Score = 5,
}

impl BlobKind {
    pub fn dir(self) -> &'static str {
        match self {
            BlobKind::Text => "text",
            BlobKind::Audio => "audio",
            BlobKind::Model => "model",
            BlobKind::Bundle => "bundle",
            BlobKind::Score => "score",
        }
    }
}

/// Where a blob is: its kind, its hash and its size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRef {
    pub kind: BlobKind,
    pub hash: Hash32,
    pub size: u64,
}

/// Blobs under one root directory, at `<kind>/<first two hex digits>/<hash>`.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// The store under `root`. It writes nothing: a blob makes its directory
    /// when it arrives.
    pub fn open(root: &Path) -> Store {
        Store {
            root: root.to_path_buf(),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Writes a blob and returns where it is. Writing the same bytes again is
    /// a no-op that returns the same reference.
    pub fn put(&self, kind: BlobKind, bytes: &[u8]) -> Result<BlobRef> {
        let blob = BlobRef {
            kind,
            hash: sha256(bytes),
            size: bytes.len() as u64,
        };
        if self.path(kind, &blob.hash).exists() {
            return Ok(blob);
        }
        self.write(&blob, bytes)
    }

    /// Writes a blob over whatever is at its path.
    pub fn replace(&self, kind: BlobKind, bytes: &[u8]) -> Result<BlobRef> {
        let blob = BlobRef {
            kind,
            hash: sha256(bytes),
            size: bytes.len() as u64,
        };
        self.write(&blob, bytes)
    }

    fn write(&self, blob: &BlobRef, bytes: &[u8]) -> Result<BlobRef> {
        let path = self.path(blob.kind, &blob.hash);
        let parent = path.parent().context("a blob path has a parent")?;
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        let mut file =
            NamedTempFile::new_in(parent).with_context(|| format!("writing {}", path.display()))?;
        file.write_all(bytes)?;
        file.persist(&path)
            .map_err(|e| anyhow::anyhow!("{}: {}", path.display(), e.error))?;
        Ok(BlobRef {
            kind: blob.kind,
            hash: blob.hash,
            size: blob.size,
        })
    }

    pub fn has(&self, kind: BlobKind, hash: &Hash32) -> bool {
        self.path(kind, hash).exists()
    }

    /// The blob's bytes; an error when it is missing.
    pub fn get(&self, kind: BlobKind, hash: &Hash32) -> Result<Vec<u8>> {
        let path = self.path(kind, hash);
        fs::read(&path).with_context(|| format!("reading the blob {}", path.display()))
    }

    pub fn put_json<T: Serialize>(&self, value: &T) -> Result<Hash32> {
        Ok(self.put(BlobKind::Text, &serde_json::to_vec(value)?)?.hash)
    }

    pub fn get_json<T: DeserializeOwned>(&self, hash: &Hash32) -> Result<T> {
        Ok(serde_json::from_slice(&self.get(BlobKind::Text, hash)?)?)
    }

    pub fn path(&self, kind: BlobKind, hash: &Hash32) -> PathBuf {
        self.root
            .join(kind.dir())
            .join(hash.prefix())
            .join(hash.to_string())
    }
}

#[cfg(test)]
mod tests;
