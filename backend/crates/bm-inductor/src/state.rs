//! Scheduler state: the ledger the orchestrator owns.

use bm_core::{config::Settings, Layout};
use bm_proto::{Machine, Stage, Task};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, VecDeque};

mod design;
mod exclusive;
mod index;
mod ledger;
mod model;
mod observe;
mod offer;
mod ops;
mod plan;
mod reclaim;
mod reconcile;
mod relink;
mod retire;

const LEASE_SECS: [(Stage, u64); 4] = [
    (Stage::Crawl, 600),
    (Stage::Digest, 1200),
    (Stage::Render, 5400),
    (Stage::Merge, 1800),
];

fn lease_for(stage: Stage) -> u64 {
    LEASE_SECS
        .iter()
        .find(|(s, _)| *s == stage)
        .map(|(_, l)| *l)
        .unwrap_or(600)
}

/// How much longer than the stage's own lease one **batched** assignment may
/// It is not `n ×` the single-take lease either. That value is a "this is
/// definitely stuck" bound rather than an estimate, a take is seconds to a
const LEASE_BATCH_MAX_FACTOR: u64 = 4;

/// The lease for an assignment covering `n` takes of `stage`.
fn lease_for_batch(stage: Stage, n: usize) -> u64 {
    let base = lease_for(stage);
    base.saturating_mul(n.max(1) as u64)
        .min(base.saturating_mul(LEASE_BATCH_MAX_FACTOR))
}

/// Reported failures before a row is shelved (parked for an operator).
fn shelve_after(stage: Stage) -> u32 {
    match stage {
        Stage::Digest => 15,
        _ => 3,
    }
}

/// Maximum number of events kept in memory. Older entries fall off the front.
const EVENT_CAP: usize = 200;

/// An event from the scheduler: task completion/failure, lease expiry, operator
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub id: u64,
    pub ts: u64,
    /// `"info"` | `"ok"` | `"warn"` | `"error"`
    pub level: String,
    pub text: String,
}

pub struct Inner {
    pub layout: Layout,
    pub settings: Settings,
    pub tasks: HashMap<String, Task>,
    /// The binding the ledger's tasks were created under, from the last save.
    pub ledger_profile: Option<bm_core::profile::Binding>,
    pub machines: HashMap<String, Machine>,
    pub workers: HashMap<String, String>,
    /// Advertised capabilities per worker, refreshed at every registration.
    pub caps: HashMap<String, Vec<String>>,
    pub beats: HashMap<String, bm_proto::Heartbeat>,
    /// Addresses an operator has `:drop`ped. A worker still running on one is
    /// refused — its beat ignored, its polls unanswered — so a forgotten box
    /// cannot walk back in as a nameless stray. Re-binding clears it.
    pub(crate) dropped: BTreeSet<String>,
    /// Boot time: the orphan pass in `reap` stays quiet for the first 120s
    pub started_at: u64,
    /// Ring buffer of scheduler events surfaced to the TUI.
    pub events: VecDeque<EventRecord>,
    next_event_id: u64,
    /// Graceful-stop latch, set by the shutdown op and read on every
    pub shutdown_requested: bool,
    /// Drain-then-exit arm: when set, the latch above fires on its own the
    pub shutdown_when_idle: bool,
    /// **The dispatcher is held until an operator says go.**
    /// restart always comes up held. Persisting it would turn "the fleet was
    /// running last night" into "start automatically on boot", which is the
    pub dispatch_held: bool,
    /// Completed-task ledger behind the Stats pane: per-worker per-stage
    pub stats: StatsAgg,
    /// The exclusive-write queue: surgeries that wait for the work they
    pub(crate) exclusive: Vec<exclusive::Exclusive>,
    /// Ledger rows this build could not deserialise, kept **verbatim** and
    pub unreadable_tasks: Vec<serde_json::Value>,
    /// Boxes taken out of service whose cloud-side delete has not succeeded
    /// yet. Persisted, so a restart resumes the delete instead of leaking it.
    pub(crate) intents: Vec<DeleteIntent>,
    /// Chapters whose merge just landed and whose bytes still have to go to the
    /// author API (`upload.on_merge`). In memory only: a restart uploads
    /// nothing, and `:upload` still catches whatever this lost.
    pub(crate) upload_pending: Vec<u32>,
    /// Chapters the server has confirmed, by number. Persisted: with
    /// `retain.output` off the files are gone, so this is the only proof a
    /// chapter was merged and delivered, and reconcile must not rebuild it.
    pub(crate) delivered: std::collections::BTreeMap<u32, Delivery>,
    /// Short-lived model download grants, in memory only.
    pub(crate) model_grants: Vec<model::ModelGrantEntry>,
}

/// One confirmed delivery: the bytes the server now holds, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub sha256: String,
    pub at: u64,
}

/// Delete this id on this provider, until the provider agrees it is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteIntent {
    pub provider: String,
    pub provider_id: String,
    /// The registry key it was, for the log line and the operator.
    pub addr: String,
    /// Why the box was reclaimed, so the line reads `killed: idle-paused`.
    pub why: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub last_error: Option<String>,
    pub created: u64,
}

/// Per-worker per-stage completions, with a capped run of durations.
#[derive(Debug, Default)]
pub struct StatsAgg {
    counts: HashMap<String, HashMap<String, u64>>,
    durations: HashMap<String, Vec<f64>>,
}

/// Recent samples feeding one stage average. Same window as the file
const STATS_WINDOW: usize = 20;

impl StatsAgg {
    pub fn record(&mut self, worker: &str, stage: Stage, secs: f64) {
        *self
            .counts
            .entry(worker.to_string())
            .or_default()
            .entry(stage.as_str().to_string())
            .or_insert(0) += 1;
        if secs > 0.0 {
            let d = self
                .durations
                .entry(stage.as_str().to_string())
                .or_default();
            d.push(secs);
            if d.len() > STATS_WINDOW {
                d.remove(0);
            }
        }
    }

    pub fn summary(&self) -> serde_json::Value {
        let avg: HashMap<_, _> = Stage::ALL
            .iter()
            .filter_map(|st| {
                let d = self.durations.get(st.as_str())?;
                bm_core::eta::median(d).map(|m| (st.as_str().to_string(), m))
            })
            .collect();
        serde_json::json!({ "counts": self.counts, "avg_task_secs": avg })
    }
}

#[cfg(test)]
mod tests;
