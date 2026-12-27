//! Signed, short-lived Worker Grant bearer tokens minted by the Conductor and
//! verified locally by Workers with zero round-trips back to the Conductor.

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use bm_protocol::{GrantScope, WorkerGrantClaims};
use ring::hmac;
use std::time::{SystemTime, UNIX_EPOCH};

/// Current UTC Unix timestamp in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Mints an HMAC-SHA256 signed bearer token (`<b64url-payload>.<b64url-sig>`).
pub fn mint_grant(secret: &str, claims: &WorkerGrantClaims) -> Result<String> {
    if secret.is_empty() {
        bail!("cannot mint a worker grant with an empty secret");
    }
    let payload = serde_json::to_vec(claims)?;
    let encoded_payload = URL_SAFE_NO_PAD.encode(&payload);
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, encoded_payload.as_bytes());
    let encoded_sig = URL_SAFE_NO_PAD.encode(tag.as_ref());
    Ok(format!("{encoded_payload}.{encoded_sig}"))
}

/// Verifies signature, expiry, and scope on a Worker Grant bearer token.
pub fn verify_grant(
    secret: &str,
    token: &str,
    now: u64,
    required: GrantScope,
) -> Result<WorkerGrantClaims> {
    if secret.is_empty() {
        bail!("worker grant secret is empty");
    }
    let Some((encoded_payload, encoded_sig)) = token.split_once('.') else {
        bail!("malformed worker grant token");
    };
    if encoded_sig.contains('.') {
        bail!("malformed worker grant token");
    }
    let sig = URL_SAFE_NO_PAD
        .decode(encoded_sig)
        .context("invalid worker grant signature encoding")?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::verify(&key, encoded_payload.as_bytes(), &sig)
        .map_err(|_| anyhow::anyhow!("invalid worker grant signature"))?;
    let payload = URL_SAFE_NO_PAD
        .decode(encoded_payload)
        .context("invalid worker grant payload encoding")?;
    let claims: WorkerGrantClaims =
        serde_json::from_slice(&payload).context("invalid worker grant claims")?;
    if now >= claims.exp_unix {
        bail!("worker grant expired");
    }
    if !claims.scope.allows(required) {
        bail!(
            "worker grant scope {:?} does not allow {:?}",
            claims.scope,
            required
        );
    }
    Ok(claims)
}

#[cfg(test)]
mod tests;
