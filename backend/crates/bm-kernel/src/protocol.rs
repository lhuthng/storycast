//! The messages on the worker wire beside the frames: the join, an offer,
//! a result, a stop (spec §13).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::hash::{BuildHasher, Hash, Hasher};
use std::io::{Read, Write};

use crate::hex;
use crate::ids::Unit;
use crate::job::Done;
use crate::keys::Key;
use crate::ledger::LogKind;
use crate::steps::StepId;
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
    },
    /// The stop was taken.
    Stopped {
        workspace: String,
    },
}

/// Writes one message.
pub fn send(to: &mut impl Write, message: &Message) -> std::io::Result<()> {
    wire::write_message(to, &serde_json::to_value(message)?)
}

/// Reads one message. Anything else on the wire is an error that says what came.
pub fn receive(from: &mut impl Read) -> Result<Message> {
    match wire::read_frame(from)? {
        Frame::Message(value) => serde_json::from_value(value)
            .map_err(|e| anyhow::anyhow!("a message on the worker wire: {e}")),
        frame => bail!("expected a message on the worker wire, got {frame:?}"),
    }
}

/// A fresh join secret: 32 bytes from the operating system's randomness, in hex.
#[allow(clippy::manual_hash_one)]
pub fn new_secret() -> String {
    let random = std::collections::hash_map::RandomState::new();
    let mut bytes = Vec::with_capacity(32);
    for salt in 0u64..4 {
        let mut hasher = random.build_hasher();
        salt.hash(&mut hasher);
        bytes.extend_from_slice(&hasher.finish().to_le_bytes());
    }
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
