//! The messages on the worker wire beside the frames: the join, an offer,
//! a result, a stop (spec §13).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};

use crate::hex;
use crate::ids::Unit;
use crate::job::Done;
use crate::keys::Key;
use crate::ledger::LogKind;
use crate::steps::StepId;
use crate::tier::Tier;
use crate::wire::{self, Entry, Frame};

/// The function-interface version this build speaks. A worker with another
/// one is offered nothing (spec §22).
pub const INTERFACE: u32 = 1;

/// One message, as JSON in a `message` frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        name: String,
        secret: String,
        interface: u32,
        runtimes: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        prefer: Vec<Tier>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_jobs: Option<u16>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        version: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        git_sha: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release_tag: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        capabilities: Vec<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        worker_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        priority_chain: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        disabled_steps: Vec<String>,
    },
    /// The worker speaks another interface; it should update to `tag`.
    Update {
        tag: String,
        repo: String,
        why: String,
    },
    Welcome {
        interface: u32,
        heartbeat_ms: u64,
    },
    Refused {
        why: String,
    },
    /// One job for the worker. A `need` frame with every blob follows.
    Offer {
        job: u64,
        workspace: String,
        unit: Unit,
        step: StepId,
        key: Key,
        events: Vec<LogKind>,
        #[serde(default)]
        route_health: Value,
    },
    /// The worker has every blob of the offer.
    Accepted,
    /// The worker is alive; `job` is the one it is running.
    Beat {
        job: Option<u64>,
    },
    /// The job ended. A blob stream with what it wrote follows.
    Done {
        job: u64,
        done: Done,
        blobs: Vec<Entry>,
    },
    /// The job broke before it could end.
    Error {
        job: u64,
        why: String,
    },
    /// One side is going away.
    Bye {
        why: String,
    },
    /// Stop scheduling one workspace's run.
    Stop {
        workspace: String,
        #[serde(default)]
        secret: String,
    },
    /// The stop was taken.
    Stopped {
        workspace: String,
    },
    /// Conductor asks the worker to abort an obsolete in-flight job immediately.
    Cancel {
        job: u64,
        why: String,
    },
    /// Worker confirms a cancelled job was aborted.
    Cancelled {
        job: u64,
    },
    /// Conductor asks the worker to re-probe its tools and engine weights live.
    RecheckCapabilities,
    /// Worker reports its refreshed tools and engine capabilities live.
    Capabilities {
        runtimes: Vec<String>,
        capabilities: Vec<String>,
    },
    /// Conductor pushes live worker policy updates (control parity).
    SetWorkerPolicy {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alias: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority_chain: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disabled_steps: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_jobs: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_off: Option<bm_protocol::AutoOffPolicy>,
    },
    /// Conductor asks the worker to download an engine's runtime and weights.
    InstallEngine {
        engine: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release_tag: Option<String>,
        #[serde(default)]
        needs_bm_tts: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<crate::engine::WeightSource>,
    },
    /// Worker reports the outcome of an engine install.
    EngineInstallResult {
        engine: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
}

/// Writes one message as a single complete frame.
pub fn send(to: &mut impl Write, message: &Message) -> std::io::Result<()> {
    let value = serde_json::to_value(message)?;
    let mut buf = Vec::new();
    wire::write_message(&mut buf, &value)?;
    to.write_all(&buf)
}

/// Reads one message. Anything else on the wire is an error that says what came.
pub fn receive(from: &mut impl Read) -> Result<Message> {
    match wire::read_frame(from)? {
        Frame::Message(value) => serde_json::from_value(value)
            .map_err(|e| anyhow::anyhow!("a message on the worker wire: {e}")),
        frame => bail!("expected a message on the worker wire, got {frame:?}"),
    }
}

/// A fresh join secret: 32 bytes from the operating system's CSPRNG, in hex.
pub fn new_secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("OS CSPRNG unavailable");
    hex::encode(&bytes)
}

/// Whether two secrets are equal, in time that does not depend on where they differ.
pub fn secret_matches(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests;
