//! Canonical acting mood, sampling cluster and per-unit delivery.

use super::plan::seg_text;
use serde_json::Value;

/// Mood -> (temperature, silence_p). Calm reads steady; hot moods swing wider.
pub const MOOD_TAKE: [(&str, f64, f64); 18] = [
    ("neutral", 0.80, 0.15),
    ("calm", 0.72, 0.12),
    ("reflective", 0.75, 0.18),
    ("grand", 0.85, 0.20),
    ("sarcastic", 0.85, 0.12),
    ("ironic", 0.85, 0.12),
    ("amused", 0.90, 0.12),
    ("excited", 0.92, 0.10),
    ("smug", 0.88, 0.12),
    ("happy", 0.90, 0.10),
    ("sad", 0.85, 0.22),
    ("angry", 0.90, 0.18),
    ("cold", 0.70, 0.15),
    ("stern", 0.72, 0.18),
    ("urgent", 0.92, 0.08),
    ("surprised", 0.90, 0.10),
    ("shocked", 0.90, 0.20),
    ("gossipy", 0.88, 0.10),
];

/// Canonical acting mood. Keeps distinctions that the sampling cluster loses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mood {
    Neutral,
    Calm,
    Reflective,
    Grand,
    Sarcastic,
    Ironic,
    Amused,
    Excited,
    Happy,
    Smug,
    Sad,
    Angry,
    Cold,
    Stern,
    Urgent,
    Surprised,
    Shocked,
    Gossipy,
    Panicked,
    Whispering,
    Other(String),
}

impl Mood {
    /// Parse the script's free-form mood string.
    pub fn parse(raw: &str) -> Mood {
        let first = raw
            .split_whitespace()
            .next()
            .unwrap_or("neutral")
            .to_lowercase();
        let first = first.trim_matches(|c| c == ',' || c == '.');
        match first {
            "" | "flat" | "monotone" | "expository" | "narrative" | "matter-of-fact" | "mildly"
            | "observant" | "descriptive" | "indifferent" | "awkward" | "pragmatic" | "casual"
            | "neutral" => Mood::Neutral,
            "calm" | "serene" | "unconcerned" => Mood::Calm,
            "reflective" => Mood::Reflective,
            "grand" => Mood::Grand,
            "sarcastic" => Mood::Sarcastic,
            "ironic" => Mood::Ironic,
            "amused" => Mood::Amused,
            "excited" | "amazed" | "earnest" | "playful" | "pleading" | "warm" | "admiring" => {
                Mood::Excited
            }
            "happy" => Mood::Happy,
            "smug" | "satisfied" | "self-satisfied" => Mood::Smug,
            "sad" | "helpless" | "resigned" | "subdued" | "pouting" => Mood::Sad,
            "angry" | "annoyed" => Mood::Angry,
            "cold" | "aloof" | "arrogant" | "strict" => Mood::Cold,
            "stern" => Mood::Stern,
            "urgent" | "hasty" => Mood::Urgent,
            "surprised" => Mood::Surprised,
            "shocked" => Mood::Shocked,
            "gossipy" => Mood::Gossipy,
            "panicked" | "panic" | "fear" | "fearful" | "terrified" | "scared" | "afraid" => {
                Mood::Panicked
            }
            "whispering" | "whisper" => Mood::Whispering,
            other => Mood::Other(other.to_string()),
        }
    }

    /// The coarse cluster used by [`take_for_mood`] and the take key.
    pub fn take_mood(&self) -> &str {
        match self {
            Mood::Neutral => "neutral",
            Mood::Calm | Mood::Reflective => "calm",
            Mood::Grand | Mood::Excited | Mood::Happy => "excited",
            Mood::Sarcastic | Mood::Ironic | Mood::Amused => "amused",
            Mood::Smug => "smug",
            Mood::Sad => "sad",
            Mood::Angry => "angry",
            Mood::Cold | Mood::Stern => "cold",
            Mood::Urgent => "urgent",
            Mood::Surprised => "surprised",
            Mood::Shocked => "shocked",
            Mood::Gossipy => "gossipy",
            Mood::Panicked => "panicked",
            Mood::Whispering => "whispering",
            Mood::Other(raw) => raw,
        }
    }

    pub fn take_params(&self) -> (f64, f64) {
        take_for_mood(self.take_mood())
    }
}

/// The acting-mood vocabulary rendered for the digest prompt.
pub fn mood_palette() -> String {
    MOOD_TAKE
        .iter()
        .map(|(m, _, _)| *m)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn take_for_mood(cluster: &str) -> (f64, f64) {
    MOOD_TAKE
        .iter()
        .find(|(m, _, _)| *m == cluster)
        .map(|(_, t, s)| (*t, *s))
        .unwrap_or((0.80, 0.15))
}

/// One render unit's resolved delivery: canonical mood and sampling values.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    mood: Mood,
    temperature: f64,
    silence_p: f64,
}

impl Delivery {
    /// Resolve a script mood string.
    pub fn for_mood(raw: &str) -> Delivery {
        let mood = Mood::parse(raw);
        let (temperature, silence_p) = mood.take_params();
        Delivery {
            mood,
            temperature,
            silence_p,
        }
    }

    /// Resolve a run of segments: the hottest mood wins, as before.
    pub fn for_segments(segments: &[Value], idx: &[usize]) -> Delivery {
        let mut best: Option<Delivery> = None;
        for i in idx {
            let mood = segments
                .get(*i)
                .and_then(|s| s.get("mood"))
                .and_then(|m| m.as_str())
                .unwrap_or("neutral");
            let cand = Delivery::for_mood(mood);
            if best
                .as_ref()
                .is_none_or(|b| cand.temperature > b.temperature)
            {
                best = Some(cand);
            }
        }
        best.unwrap_or_else(|| Delivery::for_mood("neutral"))
    }

    pub fn mood(&self) -> &Mood {
        &self.mood
    }

    pub fn take_mood(&self) -> &str {
        self.mood.take_mood()
    }

    pub fn temperature(&self) -> f64 {
        self.temperature
    }

    pub fn silence_p(&self) -> f64 {
        self.silence_p
    }
}

/// Plain joined text for local engines (the acting style is baked into the
pub fn run_text(segments: &[Value], idx: &[usize]) -> String {
    idx.iter()
        .map(|i| seg_text(&segments[*i]))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests;
