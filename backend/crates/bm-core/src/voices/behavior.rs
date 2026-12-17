//! Engine behaviors the static declarations cannot express.

use super::consts::{
    chatterbox_policy, gemini_policy, pocket_policy, vieneu_policy, EngineDecl, VoicePolicy,
    CHATTERBOX, GEMINI, POCKET, VIENEU,
};
use crate::assemble::Mood;

/// How an engine's roster labels are read into voice metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LabelStyle {
    /// Positional gender/accent/style fields, as the VieNeu SDK labels them.
    #[default]
    PresetFields,
    /// A display name followed by a reference-clip summary.
    ReferenceClip,
}

/// One engine's behavior: a new engine adds a declaration and this impl.
pub trait EngineBehavior: Sync {
    /// The engine's static metadata.
    fn declaration(&self) -> &'static EngineDecl;
    /// Whether the renderer plans one wav per speaker run.
    fn speaks_runs(&self) -> bool {
        false
    }
    /// How roster labels are parsed.
    fn label_style(&self) -> LabelStyle {
        LabelStyle::PresetFields
    }
    /// Minimum reference-clip duration, when the engine rejects shorter clips.
    fn ref_clip_floor_secs(&self) -> Option<f64> {
        None
    }
    /// Whether model setup prefers the engine's pinned Hugging Face files.
    fn prefers_hf_source(&self) -> bool {
        false
    }
    /// The engine's default voice policy.
    fn policy(&self) -> VoicePolicy;
    /// Whole-utterance expression directives for a canonical mood.
    fn expression(&self, _mood: &Mood) -> &'static [&'static str] {
        &[]
    }
}

/// Chatterbox rejects reference clips of five seconds or less; pad to this floor.
const CHATTERBOX_REF_FLOOR_SECS: f64 = 5.2;

struct VieneuBehavior;

impl EngineBehavior for VieneuBehavior {
    fn declaration(&self) -> &'static EngineDecl {
        &VIENEU
    }
    fn speaks_runs(&self) -> bool {
        true
    }
    fn policy(&self) -> VoicePolicy {
        vieneu_policy()
    }
}

struct GeminiBehavior;

impl EngineBehavior for GeminiBehavior {
    fn declaration(&self) -> &'static EngineDecl {
        &GEMINI
    }
    fn policy(&self) -> VoicePolicy {
        gemini_policy()
    }
}

struct PocketBehavior;

impl EngineBehavior for PocketBehavior {
    fn declaration(&self) -> &'static EngineDecl {
        &POCKET
    }
    fn policy(&self) -> VoicePolicy {
        pocket_policy()
    }
}

struct ChatterboxBehavior;

impl EngineBehavior for ChatterboxBehavior {
    fn declaration(&self) -> &'static EngineDecl {
        &CHATTERBOX
    }
    fn label_style(&self) -> LabelStyle {
        LabelStyle::ReferenceClip
    }
    fn ref_clip_floor_secs(&self) -> Option<f64> {
        Some(CHATTERBOX_REF_FLOOR_SECS)
    }
    fn prefers_hf_source(&self) -> bool {
        true
    }
    fn policy(&self) -> VoicePolicy {
        chatterbox_policy()
    }
    fn expression(&self, mood: &Mood) -> &'static [&'static str] {
        match mood {
            Mood::Angry => &["[angry]"],
            Mood::Panicked => &["[fear]"],
            Mood::Surprised | Mood::Shocked => &["[surprised]"],
            Mood::Sarcastic | Mood::Ironic | Mood::Smug => &["[sarcastic]"],
            Mood::Excited | Mood::Happy => &["[happy]"],
            Mood::Grand => &["[dramatic]"],
            Mood::Reflective => &["[narration]"],
            Mood::Whispering => &["[whispering]"],
            _ => &[],
        }
    }
}

const BEHAVIORS: &[&dyn EngineBehavior] = &[
    &VieneuBehavior,
    &GeminiBehavior,
    &PocketBehavior,
    &ChatterboxBehavior,
];

/// `engine`'s behavior, or `None` when nothing declares that name.
pub fn behavior(engine: &str) -> Option<&'static dyn EngineBehavior> {
    BEHAVIORS
        .iter()
        .copied()
        .find(|b| b.declaration().name == engine)
}

/// Whether `engine` plans one wav per speaker run.
pub fn speaks_runs(engine: &str) -> bool {
    behavior(engine).is_some_and(|b| b.speaks_runs())
}

/// How `engine` reads roster labels.
pub fn label_style(engine: &str) -> LabelStyle {
    behavior(engine)
        .map(|b| b.label_style())
        .unwrap_or_default()
}

/// The shortest reference clip `engine` accepts, when it enforces a floor.
pub fn ref_clip_floor_secs(engine: &str) -> Option<f64> {
    behavior(engine).and_then(|b| b.ref_clip_floor_secs())
}

/// Whether model setup prefers `engine`'s pinned Hugging Face files.
pub fn prefers_hf_source(engine: &str) -> bool {
    behavior(engine).is_some_and(|b| b.prefers_hf_source())
}

/// The default voice policy for `engine`; an undeclared engine has none.
pub fn policy_for(engine: &str) -> VoicePolicy {
    behavior(engine)
        .map(|b| b.policy())
        .unwrap_or_else(|| VoicePolicy {
            engine: engine.to_string(),
            male: Vec::new(),
            female: Vec::new(),
            neutral: Vec::new(),
            default_cast: Vec::new(),
        })
}

/// Whole-utterance expression directives `engine` uses for `mood`.
pub fn expression(engine: &str, mood: &Mood) -> &'static [&'static str] {
    behavior(engine)
        .map(|b| b.expression(mood))
        .unwrap_or(&[])
}

#[cfg(test)]
mod tests;
