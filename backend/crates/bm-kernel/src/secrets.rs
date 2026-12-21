//! Secrets in a binary container apart from the settings (spec §11).

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The secrets a workspace keeps in its `secrets.bin`.
#[derive(Debug)]
pub struct Secrets {
    path: PathBuf,
    entries: BTreeMap<[u8; 32], Vec<u8>>,
}

impl Secrets {
    /// Reads the file under `dir`; a missing file is an empty one.
    pub fn open(dir: &Path) -> Result<Secrets> {
        let path = dir.join("secrets.bin");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Secrets {
                    path,
                    entries: BTreeMap::new(),
                })
            }
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        if bytes.len() < 4 || &bytes[..4] != b"BMSE" {
            bail!("{} is not a secrets file", path.display());
        }
        if bytes.len() < 10 {
            bail!("{} ends inside an entry", path.display());
        }
        if bytes[4] != 1 || bytes[5] != 0 {
            bail!("{} is not a secrets file", path.display());
        }
        let count = u32::from_le_bytes(bytes[6..10].try_into().expect("four bytes")) as usize;
        let mut at = 10;
        let mut entries = BTreeMap::new();
        for _ in 0..count {
            if bytes.len() - at < 36 {
                bail!("{} ends inside an entry", path.display());
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&bytes[at..at + 32]);
            at += 32;
            let len =
                u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes")) as usize;
            at += 4;
            if bytes.len() - at < len {
                bail!("{} ends inside an entry", path.display());
            }
            let mut value = bytes[at..at + len].to_vec();
            at += len;
            xor(&hash, &mut value);
            entries.insert(hash, value);
        }
        Ok(Secrets { path, entries })
    }

    /// The value stored under `name`.
    pub fn get(&self, name: &str) -> Option<String> {
        let hash = name_hash(name)?;
        let value = self.entries.get(&hash)?;
        String::from_utf8(value.clone()).ok()
    }

    pub fn has(&self, name: &str) -> bool {
        name_hash(name).is_some_and(|hash| self.entries.contains_key(&hash))
    }

    /// Stores the value under `name`, replacing the old one, and writes the file.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        let hash = name_hash(name).ok_or_else(|| anyhow!("{name} is not a secret name"))?;
        self.entries.insert(hash, value.as_bytes().to_vec());
        self.write()
    }

    fn write(&self) -> Result<()> {
        let mut out = Vec::new();
        out.extend_from_slice(b"BMSE");
        out.push(1);
        out.push(0);
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (hash, value) in &self.entries {
            out.extend_from_slice(hash);
            out.extend_from_slice(&(value.len() as u32).to_le_bytes());
            let mut bytes = value.clone();
            xor(hash, &mut bytes);
            out.extend_from_slice(&bytes);
        }
        let temp = self
            .path
            .with_file_name(format!(".secrets.bin.tmp-{}", std::process::id()));
        let written = fs::write(&temp, &out).and_then(|()| fs::rename(&temp, &self.path));
        if let Err(e) = written {
            let _ = fs::remove_file(&temp);
            return Err(e).with_context(|| format!("writing {}", self.path.display()));
        }
        Ok(())
    }
}

/// A name is 1 to 64 bytes of ASCII letters, digits, `-`, `_` and `.`.
fn name_hash(name: &str) -> Option<[u8; 32]> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    ok.then(|| Sha256::digest(name.as_bytes()).into())
}

/// XORs `bytes` with SHA-256 of the name hash and a little-endian counter, block by block.
fn xor(name_hash: &[u8; 32], bytes: &mut [u8]) {
    for (counter, chunk) in bytes.chunks_mut(32).enumerate() {
        let mut hasher = Sha256::new();
        hasher.update(name_hash);
        hasher.update((counter as u32).to_le_bytes());
        let block: [u8; 32] = hasher.finalize().into();
        for (byte, key) in chunk.iter_mut().zip(block) {
            *byte ^= key;
        }
    }
}

#[cfg(test)]
mod tests;
