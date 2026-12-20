//! Content hashes, artifact keys, and the builder that feeds them (spec §9).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::str::FromStr;

use crate::hex;
use crate::steps::StepId;

/// The name of a blob in the store: a SHA-256 of its bytes, as 64 hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hash32([u8; 32]);

impl Hash32 {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The first two hex digits: the store's subdirectory for this blob.
    pub fn prefix(&self) -> String {
        self.to_string()[..2].to_owned()
    }
}

impl fmt::Display for Hash32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(&self.0))
    }
}

impl FromStr for Hash32 {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        hex::decode(s)
            .map(Self)
            .ok_or_else(|| format!("not a hash, which is 64 hex digits: {s}"))
    }
}

impl TryFrom<String> for Hash32 {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Hash32> for String {
    fn from(hash: Hash32) -> String {
        hash.to_string()
    }
}

/// The name of an artifact: a hash of what it depends on, as 64 hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Key([u8; 32]);

impl Key {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(&self.0))
    }
}

impl FromStr for Key {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        hex::decode(s)
            .map(Self)
            .ok_or_else(|| format!("not a key, which is 64 hex digits: {s}"))
    }
}

impl TryFrom<String> for Key {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Key> for String {
    fn from(key: Key) -> String {
        key.to_string()
    }
}

impl From<Hash32> for Key {
    fn from(hash: Hash32) -> Key {
        Key(hash.0)
    }
}

impl From<Key> for Hash32 {
    fn from(key: Key) -> Hash32 {
        Hash32(key.0)
    }
}

/// Feeds the fields a hash is taken over.
#[derive(Default)]
pub struct KeyBuilder(Vec<u8>);

impl KeyBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one field: its byte length as a little-endian `u64`, then its bytes.
    pub fn field(mut self, bytes: &[u8]) -> Self {
        self.0
            .extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        self.0.extend_from_slice(bytes);
        self
    }

    pub fn text(self, s: &str) -> Self {
        self.field(s.as_bytes())
    }

    pub fn bytes(self) -> Vec<u8> {
        self.0
    }

    pub fn finish(self) -> Key {
        Key::from(sha256(&self.0))
    }
}

pub fn sha256(bytes: &[u8]) -> Hash32 {
    Hash32(Sha256::digest(bytes).into())
}

/// `key = H(contract, version, input keys, impl, salt)` (spec §9). Only the
/// major version enters: a minor addition rekeys nothing.
pub fn artifact_key(
    contract: &str,
    major: u8,
    inputs: &[Key],
    implementation: Hash32,
    salt: Option<u32>,
) -> Key {
    let builder = KeyBuilder::new().text(contract).field(&[major]);
    let builder = inputs
        .iter()
        .fold(builder, |b, key| b.field(key.as_bytes()));
    // A flag byte, so that no salt and a salt of 0 never hash the same.
    let mut salt_bytes = [0u8; 5];
    if let Some(salt) = salt {
        salt_bytes[0] = 1;
        salt_bytes[1..].copy_from_slice(&salt.to_le_bytes());
    }
    builder
        .field(implementation.as_bytes())
        .field(&salt_bytes)
        .finish()
}

/// `impl(step)`: the hash of a step's version and everything attached to it,
/// given as one hash per attached part (spec §9).
pub fn impl_hash(step: StepId, step_version: u32, parts: &[Hash32]) -> Hash32 {
    let builder = KeyBuilder::new()
        .text("impl")
        .text(step.name())
        .field(&step_version.to_le_bytes());
    let builder = parts
        .iter()
        .fold(builder, |b, part| b.field(part.as_bytes()));
    sha256(&builder.bytes())
}

#[cfg(test)]
mod tests;
