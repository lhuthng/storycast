//! The record: an append-only log of events, and what is current derived from it (spec §14).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::failure::{Action, Failure};
use crate::ids::Unit;
use crate::keys::{Hash32, Key};
use crate::ops::{Op, OpClass};
use crate::steps::StepId;

/// What happened between a worker and a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobEvent {
    Offered,
    Started,
    Done,
    Expired,
    Refused,
}

impl JobEvent {
    pub fn name(self) -> &'static str {
        match self {
            JobEvent::Offered => "offered",
            JobEvent::Started => "started",
            JobEvent::Done => "done",
            JobEvent::Expired => "expired",
            JobEvent::Refused => "refused",
        }
    }
}

/// Whether an attempt became the artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Accepted,
    Rejected,
}

/// One stored artifact: what it is, what it was made from and what made it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactRecord {
    pub contract: String,
    pub version: [u8; 2],
    pub key: Key,
    pub hash: Hash32,
    pub unit: Unit,
    /// `None` for a book artifact written by an op.
    pub step: Option<StepId>,
    pub inputs: Vec<Key>,
    pub attempt: u32,
    pub status: Status,
    /// `impl(step)` the attempt ran with; `None` for what an op wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<Hash32>,
    /// What `ctx.warn` said while the attempt ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Value>,
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEvent {
    pub seq: u64,
    /// Unix seconds.
    pub time: u64,
    pub kind: LogKind,
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum LogKind {
    Op {
        class: OpClass,
        op: Op,
        result: Value,
    },
    Artifact {
        #[serde(flatten)]
        record: ArtifactRecord,
    },
    /// How one gate answered, or why the kernel refused an attempt.
    Verdict {
        unit: Unit,
        step: StepId,
        attempt: u32,
        key: Key,
        action: Action,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// The gate that answered; `None` for the kernel's own refusal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// A step gave up on a unit, and why.
    Failed {
        failure: Failure,
        unit: Unit,
        key: Key,
    },
    /// A worker and a job: offered, started, done, expired or refused.
    Job {
        unit: Unit,
        step: StepId,
        key: Key,
        worker: String,
        state: JobEvent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// A step's gate sent a unit back to an earlier step, with feedback.
    Jump {
        /// The target unit: a part for a part-scope jump, else its chapter.
        unit: Unit,
        from: StepId,
        to: StepId,
        feedback: String,
    },
    /// One call to a model: what was sent, what came back, what it cost (spec §9).
    Call {
        unit: Unit,
        step: StepId,
        part: u16,
        attempt: u32,
        key: Key,
        model: String,
        tokens_in: u64,
        tokens_out: u64,
        cost: f64,
        /// The call as JSON, and the answer as it came: text blobs in the store.
        call: Hash32,
        answer: Hash32,
        verdict: Action,
        #[serde(default)]
        provider: String,
        #[serde(default)]
        tier: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requested_model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latency_ms: Option<u64>,
    },
    /// One failed route attempt during model failover.
    RouteAttempt {
        unit: Unit,
        step: StepId,
        part: u16,
        attempt: u32,
        key: Key,
        provider: String,
        model: String,
        tier: String,
        error_kind: String,
        error_code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after: Option<u64>,
        #[serde(default)]
        latency_ms: u64,
    },
}

/// The append-only log of one workspace, at `ledger.jsonl`.
#[derive(Debug)]
pub struct Ledger {
    path: PathBuf,
    events: Vec<LogEvent>,
    by_unit: HashMap<Unit, Vec<usize>>,
    redos_and_jumps: Vec<usize>,
    jumps: Vec<usize>,
    by_hash: HashMap<Hash32, Vec<Key>>,
}

impl Ledger {
    /// Reads the log at `path`; an empty log when the file does not exist.
    pub fn open(path: &Path) -> Result<Ledger> {
        let mut ledger = Ledger {
            path: path.to_path_buf(),
            events: Vec::new(),
            by_unit: HashMap::new(),
            redos_and_jumps: Vec::new(),
            jumps: Vec::new(),
            by_hash: HashMap::new(),
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Ok(ledger);
        };
        let lines: Vec<&str> = text.lines().collect();
        // Where the last complete line ends.
        let complete = text.rfind('\n').map_or(0, |at| at + 1);
        for (i, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let event: LogEvent = match serde_json::from_str(line) {
                Ok(event) => event,
                // A crash can cut the line being written. Only that line may be
                // dropped, and it is dropped from the file too: the next event
                // must not land behind the fragment on the same line.
                Err(_) if i + 1 == lines.len() && !text.ends_with('\n') => {
                    fs::OpenOptions::new()
                        .write(true)
                        .open(path)
                        .with_context(|| format!("opening the log {}", path.display()))?
                        .set_len(complete as u64)
                        .with_context(|| format!("cutting the log {}", path.display()))?;
                    break;
                }
                Err(e) => bail!("{}:{}: {e}", path.display(), i + 1),
            };
            if event.seq != ledger.next_seq() {
                bail!(
                    "{}:{}: event {} follows {}",
                    path.display(),
                    i + 1,
                    event.seq,
                    ledger.next_seq()
                );
            }
            let at = ledger.events.len();
            ledger.events.push(event);
            ledger.index_event(at);
        }
        Ok(ledger)
    }

    fn index_event(&mut self, at: usize) {
        match &self.events[at].kind {
            LogKind::Artifact { record } => {
                self.by_unit.entry(record.unit).or_default().push(at);
                if record.status == Status::Accepted {
                    let keys = self.by_hash.entry(record.hash).or_default();
                    if !keys.contains(&record.key) {
                        keys.push(record.key);
                    }
                }
            }
            LogKind::Failed { unit, .. } | LogKind::Call { unit, .. } => {
                self.by_unit.entry(*unit).or_default().push(at);
            }
            LogKind::Jump { unit, .. } => {
                self.by_unit.entry(*unit).or_default().push(at);
                self.redos_and_jumps.push(at);
                self.jumps.push(at);
            }
            LogKind::Op {
                class: OpClass::Redo,
                op: Op::Redo { .. },
                ..
            } => {
                self.redos_and_jumps.push(at);
            }
            _ => {}
        }
    }

    pub fn events(&self) -> &[LogEvent] {
        &self.events
    }

    /// Writes one event to the end of the log and returns it.
    pub fn append(&mut self, kind: LogKind) -> Result<LogEvent> {
        let event = LogEvent {
            seq: self.next_seq(),
            time: now_secs(),
            kind,
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("opening the log {}", self.path.display()))?;
        // One write for the line and its newline, so a crash leaves a cut line
        // and never a whole one the next event would be glued to.
        let mut line = serde_json::to_string(&event)?;
        line.push('\n');
        file.write_all(line.as_bytes())?;
        let at = self.events.len();
        self.events.push(event.clone());
        self.index_event(at);
        Ok(event)
    }

    fn redone_by_op(&self, at: usize, unit: &Unit, step: StepId) -> bool {
        let start = self.redos_and_jumps.partition_point(|&idx| idx <= at);
        self.redos_and_jumps[start..]
            .iter()
            .any(|&idx| match &self.events[idx].kind {
                LogKind::Op {
                    class: OpClass::Redo,
                    op: Op::Redo { from, units, .. },
                    ..
                } => covers(units, unit) && redo_affects(*from, step),
                _ => false,
            })
    }

    pub fn redone(&self, at: usize, unit: &Unit, step: StepId) -> bool {
        let start = self.redos_and_jumps.partition_point(|&idx| idx <= at);
        self.redos_and_jumps[start..]
            .iter()
            .any(|&idx| match &self.events[idx].kind {
                LogKind::Op {
                    class: OpClass::Redo,
                    op: Op::Redo { from, units, .. },
                    ..
                } => covers(units, unit) && redo_affects(*from, step),
                LogKind::Jump {
                    unit: jump_unit,
                    to,
                    ..
                } => covers(std::slice::from_ref(jump_unit), unit) && at_or_after(step, *to),
                _ => false,
            })
    }

    /// The newest jump feedback that landed on `step` for `unit`, even once
    /// the jump is consumed; a key keeps it so the accepted artifact stays current.
    pub fn jump_feedback(&self, unit: &Unit, step: StepId) -> Option<String> {
        self.jumps
            .iter()
            .rev()
            .find_map(|&idx| match &self.events[idx].kind {
                LogKind::Jump {
                    unit: at,
                    to,
                    feedback,
                    ..
                } if covers(std::slice::from_ref(at), unit) && *to == step => {
                    Some(feedback.clone())
                }
                _ => None,
            })
    }

    /// Feedback the next call must see: the newest jump that no accepted
    /// artifact of `step` on `unit` has consumed yet.
    pub fn pending_feedback(&self, unit: &Unit, step: StepId) -> Option<String> {
        let (jump_idx, feedback) = self.jumps.iter().rev().find_map(|&idx| {
            match &self.events[idx].kind {
                LogKind::Jump {
                    unit: at,
                    to,
                    feedback,
                    ..
                } if covers(std::slice::from_ref(at), unit) && *to == step => {
                    Some((idx, feedback))
                }
                _ => None,
            }
        })?;
        if let Some(indices) = self.by_unit.get(unit) {
            for &at in indices.iter().rev() {
                if at <= jump_idx {
                    break;
                }
                if let LogKind::Artifact { record } = &self.events[at].kind {
                    if record.status == Status::Accepted
                        && record.unit == *unit
                        && record.step == Some(step)
                    {
                        return None;
                    }
                }
            }
        }
        Some(feedback.clone())
    }

    /// The newest accepted artifact of that contract for that unit and step.
    pub fn latest(
        &self,
        contract: &str,
        unit: &Unit,
        step: Option<StepId>,
    ) -> Option<&ArtifactRecord> {
        let indices = self.by_unit.get(unit)?;
        for &at in indices.iter().rev() {
            let LogKind::Artifact { record } = &self.events[at].kind else {
                continue;
            };
            if record.status == Status::Accepted
                && record.contract == contract
                && record.unit == *unit
                && record.step == step
                && !record.step.is_some_and(|step| self.redone(at, unit, step))
            {
                return Some(record);
            }
        }
        None
    }

    /// Every key an accepted artifact with that content hash was stored under.
    pub fn keys_for_hash(&self, hash: Hash32) -> Vec<Key> {
        self.by_hash.get(&hash).cloned().unwrap_or_default()
    }

    /// The newest accepted artifact of that contract for that unit, whoever
    /// wrote it.
    pub fn current(&self, contract: &str, unit: &Unit) -> Option<&ArtifactRecord> {
        let indices = self.by_unit.get(unit)?;
        for &at in indices.iter().rev() {
            let LogKind::Artifact { record } = &self.events[at].kind else {
                continue;
            };
            if record.status == Status::Accepted
                && record.contract == contract
                && record.unit == *unit
                && !record.step.is_some_and(|step| self.redone(at, unit, step))
            {
                return Some(record);
            }
        }
        None
    }

    /// The newest accepted artifact of that contract for that unit, redone
    /// or not: what the workspace still holds.
    pub fn held(&self, contract: &str, unit: &Unit) -> Option<&ArtifactRecord> {
        let indices = self.by_unit.get(unit)?;
        indices.iter().rev().find_map(|&at| match &self.events[at].kind {
            LogKind::Artifact { record }
                if record.status == Status::Accepted
                    && record.contract == contract
                    && record.unit == *unit =>
            {
                Some(record)
            }
            _ => None,
        })
    }

    /// How many attempts were recorded for one key of one step on one unit.
    pub fn attempts(&self, contract: &str, unit: &Unit, step: StepId, key: &Key) -> u32 {
        let Some(indices) = self.by_unit.get(unit) else {
            return 0;
        };
        indices
            .iter()
            .filter(|&&at| match &self.events[at].kind {
                LogKind::Artifact { record } => {
                    record.contract == contract
                        && record.unit == *unit
                        && record.step == Some(step)
                        && record.key == *key
                        && !self.redone_by_op(at, unit, step)
                }
                _ => false,
            })
            .count() as u32
    }

    /// Calls that asked again under one key of one step on one unit, not redone.
    pub fn retries(&self, unit: &Unit, step: StepId, key: &Key) -> u32 {
        let Some(indices) = self.by_unit.get(unit) else {
            return 0;
        };
        indices
            .iter()
            .filter(|&&at| match &self.events[at].kind {
                LogKind::Call {
                    unit: at_unit,
                    step: at_step,
                    key: at_key,
                    verdict: Action::Retry,
                    ..
                } => {
                    at_unit == unit
                        && *at_step == step
                        && at_key == key
                        && !self.redone(at, unit, step)
                }
                _ => false,
            })
            .count() as u32
    }

    /// The failure that stopped `step` on `unit` for that key, unless an
    /// accepted artifact came after it.
    pub fn failed(&self, unit: &Unit, step: StepId, key: &Key) -> Option<&Failure> {
        let indices = self.by_unit.get(unit)?;
        for &at in indices.iter().rev() {
            match &self.events[at].kind {
                LogKind::Failed {
                    failure,
                    unit: at_unit,
                    key: of,
                } if *at_unit == *unit
                    && failure.blame == step
                    && *of == *key
                    && !self.redone(at, unit, step) =>
                {
                    return Some(failure);
                }
                LogKind::Artifact { record }
                    if record.status == Status::Accepted
                        && record.unit == *unit
                        && record.step == Some(step)
                        && !self.redone(at, unit, step) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        None
    }

    fn next_seq(&self) -> u64 {
        self.events.last().map_or(1, |event| event.seq + 1)
    }
}

/// Whether a redo of `units` covers `unit`: a chapter covers its parts.
pub(crate) fn covers(units: &[Unit], unit: &Unit) -> bool {
    units.contains(unit)
        || unit
            .chapter()
            .is_some_and(|chapter| units.contains(&Unit::Chapter { id: chapter }))
}

/// Whether an `Op::Redo` starting at `from` invalidates `step`.
/// `digest.sound` only produces sound cues (no dialogue/voice changes), so it
/// preserves `render.lines` and `render.speak` TTS takes and only re-runs
/// `digest.sound -> digest.assemble -> render.sound -> merge.mix`.
pub(crate) fn redo_affects(from: StepId, step: StepId) -> bool {
    if from == StepId::DigestSound && matches!(step, StepId::RenderLines | StepId::RenderSpeak) {
        return false;
    }
    at_or_after(step, from)
}

/// Whether `step` is `from` or comes after it on the path.
pub(crate) fn at_or_after(step: StepId, from: StepId) -> bool {
    let mut at = Some(from);
    while let Some(current) = at {
        if current == step {
            return true;
        }
        at = crate::steps::next(current);
    }
    false
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests;
