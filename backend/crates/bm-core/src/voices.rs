//! Voice rosters.

mod behavior;
mod catalogue;
mod consts;
mod label;
pub mod packs;
pub mod preset;
pub mod tags;

pub use behavior::{
    behavior, expression, label_style, policy_for, prefers_hf_source, ref_clip_floor_secs,
    speaks_runs, EngineBehavior, LabelStyle,
};
pub use catalogue::{
    effective_engine, effective_engine_lenient, effective_offline_voices, effective_policy,
    key_for_name, name_for_key, resolve_voice_name, EngineRoster, RosterFile, RosterVoice,
    CATALOGUE_JSON,
};
pub use consts::{
    adapter_language, chatterbox_policy, clamp_temperature, clones, declaration, default_language,
    dictionary, gemini_policy, hf_source, languages, max_temperature, nonverbals, output_format,
    pocket_policy, retags, store_kind, supports_nonverbal, tts_features, vieneu_policy,
    voices_language, EngineDecl, HfFile, HfSource, Nonverbal, NonverbalKind, VoicePolicy,
    VoiceStore, CHATTERBOX, ENGINES, GEMINI, GEMINI_FEMALE, GEMINI_MALE, GEMINI_NEUTRAL, POCKET,
    VIENEU, VIENEU_FEMALE, VIENEU_MALE,
};
pub use label::{enrolled_voices, offline_voices, voice_name, voices_from_labels};
pub use preset::{PresetVoice, VoicePreset};
