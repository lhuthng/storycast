//! Job weight tiers, worker capacity budgets, and preference ranking.

use serde::{Deserialize, Serialize};

use crate::steps::{Stage, StepId};

/// Weight class of a pipeline step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Heavy GPU/model render work (e.g. `render.speak`). Default weight > 50.
    Heavy,
    /// Medium CPU/audio work (e.g. `merge.mix`).
    Medium,
    /// Light LLM/text work (e.g. `digest.*`, cast/line/sound prep).
    Light,
    /// Ultra-light HTTP/HTML work (e.g. `crawl.*`).
    Tiny,
}

impl Tier {
    pub const DEFAULT_ORDER: [Tier; 4] = [Tier::Heavy, Tier::Medium, Tier::Light, Tier::Tiny];

    /// The tier's name, as `--prefer` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Tier::Heavy => "heavy",
            Tier::Medium => "medium",
            Tier::Light => "light",
            Tier::Tiny => "tiny",
        }
    }

    /// Reads a tier name.
    pub fn parse(name: &str) -> Option<Tier> {
        Tier::DEFAULT_ORDER.into_iter().find(|tier| tier.name() == name)
    }

    /// The tier of a step.
    pub fn of(step: StepId) -> Tier {
        if step == StepId::RenderSpeak {
            return Tier::Heavy;
        }
        if step == StepId::MergeMix {
            return Tier::Medium;
        }
        match step.stage() {
            Stage::Crawl => Tier::Tiny,
            Stage::Digest | Stage::Render => Tier::Light,
            Stage::Merge => Tier::Medium,
        }
    }
}

/// Capacity budget and per-tier weights assigned by the conductor to a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Weights {
    pub capacity: u16,
    pub heavy: u16,
    pub medium: u16,
    pub light: u16,
    pub tiny: u16,
    pub max_jobs: u16,
}

impl Default for Weights {
    fn default() -> Weights {
        Weights {
            capacity: 100,
            heavy: 70,
            medium: 50,
            light: 15,
            tiny: 5,
            max_jobs: 6,
        }
    }
}

impl Weights {
    /// Weight consumed by a single job of `tier`.
    pub fn weight(&self, tier: Tier) -> u16 {
        match tier {
            Tier::Heavy => self.heavy,
            Tier::Medium => self.medium,
            Tier::Light => self.light,
            Tier::Tiny => self.tiny,
        }
    }

    /// Whether a job of `tier` fits alongside `active_count` jobs using `used` weight.
    pub fn fits(&self, used: u16, active_count: usize, tier: Tier) -> bool {
        active_count < self.max_jobs as usize
            && used.saturating_add(self.weight(tier)) <= self.capacity
    }

    /// Returns a validated budget ensuring `heavy > capacity / 2` and positive weights.
    pub fn normalized(mut self, max_jobs_hint: Option<u16>) -> Weights {
        self.capacity = self.capacity.max(1);
        let min_heavy = self.capacity / 2 + 1;
        self.heavy = self.heavy.max(min_heavy);
        self.medium = self.medium.max(1);
        self.light = self.light.max(1);
        self.tiny = self.tiny.max(1);
        if let Some(hint) = max_jobs_hint.filter(|n| *n >= 1) {
            self.max_jobs = hint;
        }
        self.max_jobs = self.max_jobs.max(1);
        self
    }
}

/// Priority rank of `tier` under `prefer` (lower is higher priority).
pub fn rank(prefer: &[Tier], tier: Tier) -> usize {
    if let Some(at) = prefer.iter().position(|t| *t == tier) {
        return at;
    }
    prefer.len()
        + Tier::DEFAULT_ORDER
            .iter()
            .position(|t| *t == tier)
            .unwrap_or(Tier::DEFAULT_ORDER.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_weights_prevent_double_heavy_and_allow_light_alongside() {
        let w = Weights::default();
        assert!(w.heavy > w.capacity / 2);
        assert!(w.fits(0, 0, Tier::Heavy));
        assert!(!w.fits(w.heavy, 1, Tier::Heavy));
        assert!(w.fits(w.heavy, 1, Tier::Light));
        assert!(w.fits(w.heavy + w.light, 2, Tier::Light));
        assert!(w.fits(0, 0, Tier::Medium));
        assert!(w.fits(w.medium, 1, Tier::Medium));
        assert!(!w.fits(w.medium * 2, 2, Tier::Tiny));
    }

    #[test]
    fn step_tiers_and_preference_ranking_work() {
        assert_eq!(Tier::of(StepId::RenderSpeak), Tier::Heavy);
        assert_eq!(Tier::of(StepId::MergeMix), Tier::Medium);
        assert_eq!(Tier::of(StepId::DigestBible), Tier::Light);
        assert_eq!(Tier::of(StepId::CrawlFetch), Tier::Tiny);

        let prefer = [Tier::Medium, Tier::Heavy];
        assert!(rank(&prefer, Tier::Medium) < rank(&prefer, Tier::Heavy));
        assert!(rank(&prefer, Tier::Heavy) < rank(&prefer, Tier::Light));
        assert!(rank(&prefer, Tier::Light) < rank(&prefer, Tier::Tiny));
    }

    #[test]
    fn normalized_enforces_heavy_ceiling_and_positive_weights() {
        let w = Weights {
            capacity: 100,
            heavy: 20,
            medium: 0,
            light: 0,
            tiny: 0,
            max_jobs: 0,
        }
        .normalized(Some(4));
        assert_eq!(w.heavy, 51);
        assert_eq!(w.medium, 1);
        assert_eq!(w.light, 1);
        assert_eq!(w.tiny, 1);
        assert_eq!(w.max_jobs, 4);
    }
}
