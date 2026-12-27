//! The one-token join: what a worker needs to find and trust one conductor.

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Everything one join token carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinToken {
    pub at: String,
    pub secret: String,
    pub pin: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub repo: String,
}

impl JoinToken {
    /// A token from its parts.
    pub fn new(at: &str, secret: &str, pin: &str, tag: &str, repo: &str) -> JoinToken {
        JoinToken {
            at: at.to_owned(),
            secret: secret.to_owned(),
            pin: pin.to_owned(),
            tag: tag.to_owned(),
            repo: repo.to_owned(),
        }
    }

    /// Reads the token of the conductor that listens under `root`.
    pub fn from_root(root: &Path) -> Result<JoinToken> {
        let info_path = root.join("conductor.json");
        let text = std::fs::read_to_string(&info_path)
            .with_context(|| format!("reading {}", info_path.display()))?;
        let info: serde_json::Value = serde_json::from_str(&text)?;
        let at = info
            .get("address")
            .and_then(|value| value.as_str())
            .context("conductor.json names an address")?;
        let pin = info
            .get("tls_pin")
            .and_then(|value| value.as_str())
            .context("conductor.json names a tls_pin")?;
        let secret_path = root.join("join-secret");
        let secret = std::fs::read_to_string(&secret_path)
            .with_context(|| format!("reading {}", secret_path.display()))?;
        Ok(JoinToken::new(
            at,
            secret.trim(),
            pin,
            &crate::build_info::release_tag().unwrap_or_default(),
            crate::build_info::REPO,
        ))
    }

    /// The token as URL-safe base64 without padding.
    pub fn encode(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("a join token serializes");
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    /// Reads a token back. Anything that does not hold all three parts fails.
    pub fn decode(text: &str) -> Result<JoinToken> {
        let text = text.trim();
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(text)
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(text))
            .context("a join token is URL-safe base64")?;
        let token: JoinToken = serde_json::from_slice(&bytes).context("a join token is a JSON object")?;
        if token.at.is_empty() || token.secret.is_empty() || token.pin.is_empty() {
            bail!("a join token names an address, a secret and a pin");
        }
        Ok(token)
    }

    /// Writes `conductor.json` and `join-secret` (mode 0600 on Unix) under `root`.
    pub fn write(&self, root: &Path) -> Result<()> {
        std::fs::create_dir_all(root)?;
        let info = serde_json::json!({
            "address": self.at,
            "tls_pin": self.pin,
        });
        std::fs::write(
            root.join("conductor.json"),
            serde_json::to_string_pretty(&info)?,
        )?;
        let path = root.join("join-secret");
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            writeln!(file, "{}", self.secret)?;
        }
        #[cfg(not(unix))]
        std::fs::write(&path, format!("{}\n", self.secret))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
