//! Resemble AI's Chatterbox Turbo, pure Rust on ONNX Runtime.
//!
//! The crate loads the ONNX graphs plus the tokenizer from `models/` and uses
//! the reference clips named in `voices.json`. Conditioning is prepared lazily
//! per voice, cached up to `MAX_CACHED_VOICES`, and reloaded when `voices.json`
//! changes on disk.

mod text;

use crate::codec::normalize_loudness;
use crate::voice::stamp_of;
use anyhow::{bail, Context, Result};
use chatterbox_rs::{
    config, ChatterboxTurbo, GenerateOptions, LoadOptions, ParalinguisticTag, SpeechEncoderBuilder,
    VoiceConditioning,
};
use serde::Deserialize;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) use text::validate_expression;
use text::{clean_text, expression_prefix, pause_after_chunk, tagged_chunks};
#[cfg(test)]
use text::{expression_input, parse_expression_tag, split_chunks, word_units, MAX_CHUNK_WORDS};

/// Shared files `chatterbox-rs` opens from the model directory for all precisions.
const BASE_MODEL_FILES: [&str; 7] = [
    "speech_encoder.onnx",
    "speech_encoder.onnx_data",
    "embed_tokens.onnx",
    "embed_tokens.onnx_data",
    "conditional_decoder.onnx",
    "conditional_decoder.onnx_data",
    "tokenizer.json",
];
const LM_Q4_FILES: [&str; 2] = ["language_model_q4.onnx", "language_model_q4.onnx_data"];
const LM_FP16_FILES: [&str; 2] = ["language_model_fp16.onnx", "language_model_fp16.onnx_data"];

fn want_fp16(models_dir: &Path) -> bool {
    if let Ok(val) = std::env::var("BM_CHATTERBOX_PRECISION") {
        let v = val.trim().to_ascii_lowercase();
        if v == "fp16" {
            return true;
        }
        if v == "q4" {
            return false;
        }
    }
    let has_q4 = LM_Q4_FILES.iter().all(|f| models_dir.join(f).is_file());
    let has_fp16 = LM_FP16_FILES.iter().all(|f| models_dir.join(f).is_file());
    !has_q4 && has_fp16
}

/// Chatterbox Turbo renders mono 24 kHz audio.
const SAMPLE_RATE: usize = 24_000;
/// Cap resident `VoiceConditioning` entries so voice caches stay bounded.
const MAX_CACHED_VOICES: usize = 12;

const CHUNK_PAUSE_SECS: f32 = 0.25;
const RMS_WINDOW_SECS: f64 = 0.05;
const DEAD_SILENCE_REL: f32 = 0.003;
const DEAD_SILENCE_FLOOR: f32 = 0.001;
const TRAILING_SILENCE_SECS: f64 = 0.15;
const TRAILING_FADE_SECS: f64 = 0.015;

/// One voice from the engine's store: a reference clip and its cached
/// speech-encoder conditioning once first used.
#[derive(Debug)]
pub struct ChatterboxVoice {
    pub name: String,
    pub description: String,
    path: PathBuf,
    conditioning: Option<VoiceConditioning>,
}

#[derive(Debug, Deserialize)]
struct RawVoice {
    #[serde(default)]
    description: String,
    file: String,
}

#[derive(Debug, Deserialize)]
struct RawStore {
    #[serde(default)]
    default_voice: Option<String>,
    #[serde(default)]
    presets: BTreeMap<String, RawVoice>,
}

#[derive(Debug)]
enum LoadedModel {
    Q4(ChatterboxTurbo<f32, f32, f32, f32>),
    Fp16(ChatterboxTurbo<f32, f32, chatterbox_rs::half::f16, f32>),
}

impl LoadedModel {
    fn sample_rate(&self) -> u32 {
        match self {
            LoadedModel::Q4(m) => m.sample_rate,
            LoadedModel::Fp16(m) => m.sample_rate,
        }
    }

    fn prepare_voice_from_file(&mut self, path: &Path) -> Result<VoiceConditioning> {
        match self {
            LoadedModel::Q4(m) => m.prepare_voice_from_file(path).map_err(Into::into),
            LoadedModel::Fp16(m) => m.prepare_voice_from_file(path).map_err(Into::into),
        }
    }

    fn generate_with_voice(
        &mut self,
        text: &str,
        conditioning: &VoiceConditioning,
        options: GenerateOptions,
    ) -> Result<Vec<f32>> {
        match self {
            LoadedModel::Q4(m) => m.generate_with_voice(text, conditioning, options).map_err(Into::into),
            LoadedModel::Fp16(m) => m.generate_with_voice(text, conditioning, options).map_err(Into::into),
        }
    }
}

/// The loaded Chatterbox Turbo model plus every voice in the store.
#[derive(Debug)]
pub struct Chatterbox {
    model: LoadedModel,
    models_dir: PathBuf,
    voices_path: PathBuf,
    voices_stamp: Option<(SystemTime, u64)>,
    cache_order: VecDeque<String>,
    pub voices: BTreeMap<String, ChatterboxVoice>,
    pub default_voice: Option<String>,
}

impl Chatterbox {
    /// Validate the ONNX tree and voice store, then load the graphs.
    pub fn load(models_dir: &Path, voices_path: &Path, threads: usize) -> Result<Chatterbox> {
        let use_fp16 = want_fp16(models_dir);
        ensure_model_files(models_dir, use_fp16)?;
        let (voices, default_voice) = load_voices(models_dir, voices_path)?;
        let voices_stamp = stamp_of(voices_path);

        *config::ONNX_DIR
            .write()
            .map_err(|_| anyhow::anyhow!("the Chatterbox ONNX directory lock is poisoned"))? =
            models_dir.to_path_buf();
        *config::TOKENIZER_PATH
            .write()
            .map_err(|_| anyhow::anyhow!("the Chatterbox tokenizer path lock is poisoned"))? =
            models_dir.join("tokenizer.json");

        let environment = crate::engine::environment()?;
        let model = if use_fp16 {
            let options = load_options_fp16(&environment, threads)?;
            LoadedModel::Fp16(
                ChatterboxTurbo::load_with_environment_and_options(&environment, options)
                    .context("loading the Chatterbox Turbo FP16 ONNX model")?,
            )
        } else {
            let options = load_options_q4(&environment, threads)?;
            LoadedModel::Q4(
                ChatterboxTurbo::load_with_environment_and_options(&environment, options)
                    .context("loading the Chatterbox Turbo Q4 ONNX model")?,
            )
        };
        Ok(Chatterbox {
            model,
            models_dir: models_dir.to_path_buf(),
            voices_path: voices_path.to_path_buf(),
            voices_stamp,
            cache_order: VecDeque::new(),
            voices,
            default_voice,
        })
    }

    /// Reload `voices.json` when its mtime or length changed, preserving cached
    /// conditioning for voices whose file path did not change. Returns `true`
    /// when a reload succeeded.
    pub fn refresh_voices(&mut self) -> bool {
        let stamp = stamp_of(&self.voices_path);
        if stamp.is_none() || stamp == self.voices_stamp {
            return false;
        }
        if reload_voices_into(
            &mut self.voices,
            &mut self.default_voice,
            &mut self.cache_order,
            &self.models_dir,
            &self.voices_path,
        ) {
            self.voices_stamp = stamp;
            true
        } else {
            false
        }
    }

    /// Resolve a requested voice name, case- and separator-insensitively.
    pub fn resolve(&self, name: Option<&str>) -> Result<&ChatterboxVoice> {
        resolve_voice(&self.voices, self.default_voice.as_deref(), name)
    }

    /// Text to 24 kHz mono samples, whole.
    pub fn generate(
        &mut self,
        text: &str,
        voice: &str,
        temperature: f64,
        seed: u64,
        expression: &[String],
    ) -> Result<(Vec<f32>, usize)> {
        self.refresh_voices();
        let prefix = expression_prefix(expression)?;
        let key = self.resolve(Some(voice))?.name.clone();
        if self
            .voices
            .get(&key)
            .is_some_and(|v| v.conditioning.is_some())
        {
            touch_lru(&mut self.cache_order, &key);
        } else {
            let path = self.voices[&key].path.clone();
            let conditioning = self
                .model
                .prepare_voice_from_file(&path)
                .with_context(|| format!("enrolling voice {key:?} from {}", path.display()))?;
            evict_for_insert(
                &mut self.voices,
                &mut self.cache_order,
                MAX_CACHED_VOICES,
                |v| v.conditioning = None,
            );
            if let Some(v) = self.voices.get_mut(&key) {
                v.conditioning = Some(conditioning);
            }
            touch_lru(&mut self.cache_order, &key);
        }
        let conditioning = self.voices[&key]
            .conditioning
            .as_ref()
            .with_context(|| format!("voice {key:?} was not enrolled"))?;
        let cleaned = clean_text(text);
        let chunks = tagged_chunks(&cleaned, &prefix);
        let sr = self.model.sample_rate() as usize;
        let mut options = GenerateOptions {
            temperature: (temperature as f32).clamp(0.0, 1.5),
            ..GenerateOptions::default()
        };
        let mut parts: Vec<Vec<f32>> = Vec::with_capacity(chunks.len());
        let mut pauses: Vec<f64> = Vec::with_capacity(chunks.len().saturating_sub(1));
        for (i, chunk) in chunks.iter().enumerate() {
            if i > 0 {
                pauses.push(pause_after_chunk(&chunks[i - 1]));
            }
            let speakable = chunk.chars().filter(|c| !c.is_whitespace()).count();
            let cap = (speakable * 4 + 80).clamp(80, 1024) as u32;
            options.max_new_tokens = std::num::NonZero::new(cap).unwrap();
            options.seed = seed.wrapping_add(i as u64);
            let part = self
                .model
                .generate_with_voice(chunk, conditioning, options.clone())
                .with_context(|| format!("generating {chunk:?} as {voice:?}"))?;
            parts.push(part);
        }
        let mut pcm = if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            // Subtract existing edge silence so interior chunk pauses never stack.
            crate::synth::join_with_pauses(&parts, &pauses, sr)
        };
        normalize_loudness(&mut pcm);
        trim_chunk_audio(&mut pcm, sr, "");
        Ok((pcm, sr))
    }
}

/// Move `key` to the most-recently-used end of the cache queue.
fn touch_lru(order: &mut VecDeque<String>, key: &str) {
    if let Some(pos) = order.iter().position(|k| k == key) {
        order.remove(pos);
    }
    order.push_back(key.to_string());
}

/// Evict the oldest cached entries until there is room for one more.
fn evict_for_insert<V>(
    voices: &mut BTreeMap<String, V>,
    order: &mut VecDeque<String>,
    max_cached: usize,
    mut clear: impl FnMut(&mut V),
) {
    while order.len() >= max_cached {
        if let Some(oldest) = order.pop_front() {
            if let Some(v) = voices.get_mut(&oldest) {
                clear(v);
            }
        }
    }
}

/// Reload `voices.json`, preserving cached conditioning for unchanged paths.
fn reload_voices_into(
    voices: &mut BTreeMap<String, ChatterboxVoice>,
    default_voice: &mut Option<String>,
    cache_order: &mut VecDeque<String>,
    models_dir: &Path,
    voices_path: &Path,
) -> bool {
    let Ok((mut next_voices, next_default)) = load_voices(models_dir, voices_path) else {
        return false;
    };
    for (name, next_v) in &mut next_voices {
        if let Some(old_v) = voices.get_mut(name) {
            if old_v.path == next_v.path && old_v.conditioning.is_some() {
                next_v.conditioning = old_v.conditioning.take();
            }
        }
    }
    cache_order.retain(|k| next_voices.get(k).is_some_and(|v| v.conditioning.is_some()));
    *voices = next_voices;
    *default_voice = next_default;
    true
}

/// Non-destructive trim of pure dead trailing silence only (never cuts interior audio).
fn trim_chunk_audio(pcm: &mut Vec<f32>, sample_rate: usize, _chunk_text: &str) {
    if pcm.is_empty() || sample_rate == 0 {
        return;
    }
    let peak = pcm.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
    let thresh = (peak * DEAD_SILENCE_REL).max(DEAD_SILENCE_FLOOR);
    let window = ((sample_rate as f64 * RMS_WINDOW_SECS).round() as usize).max(1);
    let active = speaking_windows(pcm, window, thresh);
    if let Some(last) = active.iter().rposition(|&on| on) {
        let end = windows_secs(last + 1, window, sample_rate);
        let target = ((end + TRAILING_SILENCE_SECS) * sample_rate as f64)
            .round() as usize;
        if target < pcm.len() {
            pcm.truncate(target);
            fade_out(pcm, sample_rate, TRAILING_FADE_SECS);
        }
    }
}

fn windows_secs(windows: usize, window: usize, sample_rate: usize) -> f64 {
    windows as f64 * window as f64 / sample_rate as f64
}

/// One bool per 50 ms window: whether its RMS reaches `thresh`.
fn speaking_windows(pcm: &[f32], window: usize, thresh: f32) -> Vec<bool> {
    let count = pcm.len().div_ceil(window);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let start = i * window;
        let end = ((i + 1) * window).min(pcm.len());
        let block = &pcm[start..end];
        let energy: f64 = block.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
        let rms = if block.is_empty() {
            0.0
        } else {
            (energy / block.len() as f64).sqrt() as f32
        };
        out.push(rms >= thresh);
    }
    out
}

fn fade_out(pcm: &mut [f32], sample_rate: usize, secs: f64) {
    let n = ((sample_rate as f64 * secs).round() as usize).min(pcm.len());
    if n == 0 {
        return;
    }
    let start = pcm.len() - n;
    for (i, sample) in pcm[start..].iter_mut().enumerate() {
        let gain = 1.0 - (i as f32 + 1.0) / n as f32;
        *sample *= gain;
    }
}

/// Configure all Chatterbox sessions through the shared ONNX Runtime builder,
/// deferring `speech_encoder` (1.04 GB) to lazy load + drop on voice enrollment.
fn load_options_q4(
    environment: &chatterbox_rs::ort::environment::Environment,
    threads: usize,
) -> Result<LoadOptions<f32, f32, f32, f32>> {
    Ok(LoadOptions::<f32, f32, f32, f32> {
        lazy_speech_encoder: true,
        speech_encoder_builder_fn: Some(SpeechEncoderBuilder::new(move |env| {
            crate::engine::ort_session_builder(env, threads)
        })),
        token_embedder_session_builder: Some(crate::engine::session_builder(environment, threads)?),
        language_model: chatterbox_rs::language_model::Metadata {
            variant: chatterbox_rs::model::Variant::<f32>::Q4,
        },
        language_model_session_builder: Some(crate::engine::session_builder(environment, threads)?),
        conditional_decoder_session_builder: Some(crate::engine::session_builder(
            environment,
            threads,
        )?),
        ..Default::default()
    })
}

fn load_options_fp16(
    environment: &chatterbox_rs::ort::environment::Environment,
    threads: usize,
) -> Result<LoadOptions<f32, f32, chatterbox_rs::half::f16, f32>> {
    Ok(LoadOptions::<f32, f32, chatterbox_rs::half::f16, f32> {
        speech_encoder: chatterbox_rs::speech_encoder::Metadata {
            variant: chatterbox_rs::model::Variant::<f32>::FP32,
        },
        speech_encoder_session_builder: None,
        lazy_speech_encoder: true,
        speech_encoder_builder_fn: Some(SpeechEncoderBuilder::new(move |env| {
            crate::engine::ort_session_builder(env, threads)
        })),
        token_embedder: chatterbox_rs::token_embedder::Metadata {
            variant: chatterbox_rs::model::Variant::<f32>::FP32,
        },
        token_embedder_session_builder: Some(crate::engine::session_builder(environment, threads)?),
        language_model: chatterbox_rs::language_model::Metadata {
            variant: chatterbox_rs::model::Variant::<chatterbox_rs::half::f16>::FP16,
        },
        language_model_session_builder: Some(crate::engine::session_builder(environment, threads)?),
        language_model_kv_device: chatterbox_rs::language_model::KvCacheDevice::default(),
        conditional_decoder: chatterbox_rs::conditional_decoder::Metadata {
            variant: chatterbox_rs::model::Variant::<f32>::FP32,
        },
        conditional_decoder_session_builder: Some(crate::engine::session_builder(
            environment,
            threads,
        )?),
        sample_rate: 24_000,
        num_kv_heads: 16,
        head_dim: 64,
    })
}

/// Read the voice store and check every reference clip exists.
fn load_voices(
    models_dir: &Path,
    voices_path: &Path,
) -> Result<(BTreeMap<String, ChatterboxVoice>, Option<String>)> {
    let raw: RawStore = serde_json::from_str(
        &std::fs::read_to_string(voices_path)
            .with_context(|| format!("reading {}", voices_path.display()))?,
    )
    .with_context(|| format!("parsing {}", voices_path.display()))?;
    if raw.presets.is_empty() {
        bail!("{} has no presets", voices_path.display());
    }
    let mut voices = BTreeMap::new();
    for (name, v) in raw.presets {
        let path = models_dir.join(&v.file);
        if !path.is_file() {
            bail!(
                "voice {name:?} points at {}, which is missing",
                path.display()
            );
        }
        voices.insert(
            name.clone(),
            ChatterboxVoice {
                name,
                description: v.description,
                path,
                conditioning: None,
            },
        );
    }
    Ok((voices, raw.default_voice))
}

/// Resolve a voice from a store map: exact, folded, then default/first.
fn resolve_voice<'a>(
    voices: &'a BTreeMap<String, ChatterboxVoice>,
    default_voice: Option<&str>,
    name: Option<&str>,
) -> Result<&'a ChatterboxVoice> {
    let want = name.map(str::trim).filter(|n| !n.is_empty());
    let Some(n) = want else {
        return default_voice
            .and_then(|d| voices.get(d))
            .or_else(|| voices.values().next())
            .context("the voice store is empty");
    };
    if let Some(v) = voices.get(n) {
        return Ok(v);
    }
    let folded = norm(n);
    if let Some(v) = voices
        .iter()
        .find(|(k, _)| norm(k) == folded)
        .map(|(_, v)| v)
    {
        return Ok(v);
    }
    bail!(
        "unknown voice {n:?} on this box — enroll it in the engine's voices.json ({} known)",
        voices.len()
    )
}

fn norm(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('_', "-")
}

/// Fail before touching ONNX Runtime if any graph file is missing.
fn ensure_model_files(models_dir: &Path, use_fp16: bool) -> Result<()> {
    let lm_files = if use_fp16 { &LM_FP16_FILES } else { &LM_Q4_FILES };
    let missing: Vec<&str> = BASE_MODEL_FILES
        .iter()
        .chain(lm_files.iter())
        .copied()
        .filter(|name| !models_dir.join(name).is_file())
        .collect();
    if !missing.is_empty() {
        bail!(
            "Chatterbox Turbo model is incomplete at {} (missing {}) — download the chatterbox model in the app",
            models_dir.display(),
            missing.join(", ")
        );
    }
    Ok(())
}

/// Chatterbox Turbo's output sample rate.
pub fn sample_rate() -> usize {
    SAMPLE_RATE
}

#[cfg(test)]
mod tests;
