//! Worker auto-off health watchdog and persistent immutable `worker_id`.

use anyhow::{Context, Result};
use bm_protocol::{AutoOffMode, AutoOffPolicy};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::hex;

/// Action requested by `AutoOffTracker` when all attached conductors stay down
/// past the configured grace period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoOffAction {
    None,
    Standby,
    Exit,
}

/// Tracks reachability across one or more attached conductors so a worker only
/// triggers auto-off when *all* attached conductors have been unreachable past
/// `policy.grace_secs`.
#[derive(Debug)]
pub struct AutoOffTracker {
    policy: AutoOffPolicy,
    conductors: BTreeMap<String, bool>,
    all_down_since: Option<Instant>,
}

impl AutoOffTracker {
    pub fn new(policy: AutoOffPolicy) -> Self {
        Self {
            policy,
            conductors: BTreeMap::new(),
            all_down_since: None,
        }
    }

    pub fn policy(&self) -> &AutoOffPolicy {
        &self.policy
    }

    pub fn set_policy(&mut self, policy: AutoOffPolicy) {
        self.policy = policy;
        if self.policy.mode == AutoOffMode::Never {
            self.all_down_since = None;
        }
    }

    /// Updates whether `conductor_id` is currently reachable.
    pub fn set_conductor_alive(&mut self, conductor_id: impl Into<String>, alive: bool, now: Instant) {
        self.conductors.insert(conductor_id.into(), alive);
        if self.any_alive() {
            self.all_down_since = None;
        } else if self.all_down_since.is_none() {
            self.all_down_since = Some(now);
        }
    }

    /// Removes a conductor from tracking (e.g. explicitly unpaired).
    pub fn remove_conductor(&mut self, conductor_id: &str, now: Instant) {
        self.conductors.remove(conductor_id);
        if self.any_alive() {
            self.all_down_since = None;
        } else if !self.conductors.is_empty() && self.all_down_since.is_none() {
            self.all_down_since = Some(now);
        }
    }

    pub fn any_alive(&self) -> bool {
        self.conductors.values().any(|&alive| alive)
    }

    /// Evaluates whether the worker should enter `Standby` or `Exit` at `now`.
    pub fn check(&mut self, now: Instant) -> AutoOffAction {
        if self.policy.mode == AutoOffMode::Never || self.any_alive() {
            return AutoOffAction::None;
        }
        let since = *self.all_down_since.get_or_insert(now);
        let grace = Duration::from_secs(self.policy.grace_secs);
        if now.saturating_duration_since(since) >= grace {
            match self.policy.mode {
                AutoOffMode::Exit => AutoOffAction::Exit,
                AutoOffMode::Standby => AutoOffAction::Standby,
                AutoOffMode::Never => AutoOffAction::None,
            }
        } else {
            AutoOffAction::None
        }
    }
}

/// Loads an existing immutable `worker_id` from `<dir>/worker-id`, or generates
/// and persists a new random `w_<16 hex>` identifier.
pub fn load_or_create_worker_id(dir: &Path) -> Result<String> {
    let path = dir.join("worker-id");
    if path.exists() {
        let existing = fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?
            .trim()
            .to_owned();
        if !existing.is_empty() {
            return Ok(existing);
        }
    }
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut bytes = [0u8; 8];
    getrandom::getrandom(&mut bytes).expect("OS CSPRNG unavailable");
    let id = format!("w_{}", hex::encode(&bytes));
    fs::write(&path, format!("{id}\n"))
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_conductor_auto_off_waits_for_all_down_and_grace_period() {
        let mut tracker = AutoOffTracker::new(AutoOffPolicy {
            mode: AutoOffMode::Standby,
            grace_secs: 60,
        });
        let t0 = Instant::now();
        tracker.set_conductor_alive("cond-a", true, t0);
        tracker.set_conductor_alive("cond-b", true, t0);
        assert_eq!(tracker.check(t0), AutoOffAction::None);

        // One conductor down, one still alive -> never triggers.
        tracker.set_conductor_alive("cond-a", false, t0 + Duration::from_secs(10));
        assert_eq!(
            tracker.check(t0 + Duration::from_secs(120)),
            AutoOffAction::None
        );

        // Both down -> waits full grace period from when both went down.
        let t_both_down = t0 + Duration::from_secs(130);
        tracker.set_conductor_alive("cond-b", false, t_both_down);
        assert_eq!(
            tracker.check(t_both_down + Duration::from_secs(59)),
            AutoOffAction::None
        );
        assert_eq!(
            tracker.check(t_both_down + Duration::from_secs(60)),
            AutoOffAction::Standby
        );

        // Reconnecting resets timer.
        tracker.set_conductor_alive("cond-a", true, t_both_down + Duration::from_secs(65));
        assert_eq!(
            tracker.check(t_both_down + Duration::from_secs(200)),
            AutoOffAction::None
        );
    }

    #[test]
    fn worker_id_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_worker_id(dir.path()).unwrap();
        assert!(first.starts_with("w_"));
        let second = load_or_create_worker_id(dir.path()).unwrap();
        assert_eq!(first, second);
    }
}
