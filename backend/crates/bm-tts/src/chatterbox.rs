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
use text::{clean_text, expression_prefix, tagged_chunks};
#[cfg(test)]
use text::{expression_input, parse_expression_tag, split_chunks, word_units, MAX_CHUNK_WORDS};

/// Every file `chatterbox-rs`'s CPU preset opens from the model directory.
const MODEL_FILES: [&str; 9] = [
    "speech_encoder.onnx",
    "speech_encoder.onnx_data",
    "embed_tokens.onnx",
    "embed_tokens.onnx_data",
    "language_model_q4.onnx",
    "language_model_q4.onnx_data",
    "conditional_decoder.onnx",
    "conditional_decoder.onnx_data",
    "tokenizer.json",
];

/// Chatterbox Turbo renders mono 24 kHz audio.
const SAMPLE_RATE: usize = 24_000;
/// Cap resident `VoiceConditioning` entries so voice caches stay bounded.
const MAX_CACHED_VOICES: usize = 12;

const CHUNK_PAUSE_SECS: f32 = 0.25;
const RMS_WINDOW_SECS: f64 = 0.05;
const RMS_THRESHOLD: f32 = 0.015;
const SILENCE_GAP_WINDOWS: usize = 7;
const SHORT_TAKE_WORDS: usize = 4;
const SHORT_ISLAND_MIN_SECS: f64 = 0.10;
const SHORT_TAKE_TAIL_SECS: f64 = 0.12;
const SHORT_TAKE_FADE_SECS: f64 = 0.040;
const TRAILING_SILENCE_SECS: f64 = 0.25;
const TRAILING_FADE_SECS: f64 = 0.020;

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

/// The loaded Chatterbox Turbo model plus every voice in the store.
#[derive(Debug)]
pub struct Chatterbox {
    model: ChatterboxTurbo<f32, f32, f32, f32>,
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
        ensure_model_files(models_dir)?;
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
        let options = load_options(&environment, threads)?;
        let model = ChatterboxTurbo::load_with_environment_and_options(&environment, options)
            .context("loading the Chatterbox Turbo ONNX model")?;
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
        let pause = (self.model.sample_rate as f32 * CHUNK_PAUSE_SECS).round() as usize;
        let mut options = GenerateOptions {
            temperature: (temperature as f32).clamp(0.0, 1.5),
            top_k: 100,
            top_p: 0.85,
            ..GenerateOptions::default()
        };
        let mut pcm: Vec<f32> = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            if i > 0 {
                pcm.resize(pcm.len() + pause, 0.0);
            }
            let speakable = chunk.chars().filter(|c| !c.is_whitespace()).count();
            let cap = (speakable * 3 + 40).clamp(48, 1024) as u32;
            options.max_new_tokens = std::num::NonZero::new(cap).unwrap();
            options.seed = seed.wrapping_add(i as u64);
            let mut part = self
                .model
                .generate_with_voice(chunk, conditioning, options.clone())
                .with_context(|| format!("generating {chunk:?} as {voice:?}"))?;
            trim_chunk_audio(&mut part, self.model.sample_rate as usize, chunk);
            pcm.extend(part);
        }
        normalize_loudness(&mut pcm);
        Ok((pcm, self.model.sample_rate as usize))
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

/// Trim hallucinated tails and long trailing silence from one synthesized chunk.
fn trim_chunk_audio(pcm: &mut Vec<f32>, sample_rate: usize, chunk_text: &str) {
    if pcm.is_empty() || sample_rate == 0 {
        return;
    }
    let window = ((sample_rate as f64 * RMS_WINDOW_SECS).round() as usize).max(1);
    let active = speaking_windows(pcm, window);
    let islands = speech_islands(&active);
    let mut cut: Option<(usize, f64)> = None;
    if spoken_word_count(chunk_text) <= SHORT_TAKE_WORDS && islands.len() >= 2 {
        let (start, end) = islands[0];
        if windows_secs(end - start, window, sample_rate) >= SHORT_ISLAND_MIN_SECS {
            let target = ((windows_secs(end, window, sample_rate) + SHORT_TAKE_TAIL_SECS)
                * sample_rate as f64)
                .round() as usize;
            cut = Some((target.min(pcm.len()), SHORT_TAKE_FADE_SECS));
        }
    }
    if let Some(last) = active.iter().rposition(|&on| on) {
        let end = windows_secs(last + 1, window, sample_rate);
        let target = ((end + TRAILING_SILENCE_SECS) * sample_rate as f64).round() as usize;
        let target = target.min(pcm.len());
        let replace = match cut {
            None => true,
            Some((current, _)) => target < current,
        };
        if target < pcm.len() && replace {
            cut = Some((target, TRAILING_FADE_SECS));
        }
    }
    if let Some((len, fade_secs)) = cut {
        if len < pcm.len() {
            pcm.truncate(len);
            fade_out(pcm, sample_rate, fade_secs);
        }
    }
}

fn windows_secs(windows: usize, window: usize, sample_rate: usize) -> f64 {
    windows as f64 * window as f64 / sample_rate as f64
}

/// One bool per 50 ms window: whether its RMS reaches the speech threshold.
fn speaking_windows(pcm: &[f32], window: usize) -> Vec<bool> {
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
        out.push(rms >= RMS_THRESHOLD);
    }
    out
}

/// Runs of active windows separated by at least `SILENCE_GAP_WINDOWS` silent ones.
fn speech_islands(active: &[bool]) -> Vec<(usize, usize)> {
    let mut islands = Vec::new();
    let mut start: Option<usize> = None;
    let mut last_active: Option<usize> = None;
    let mut silence = 0usize;
    for (i, &on) in active.iter().enumerate() {
        if on {
            if start.is_none() {
                start = Some(i);
            }
            last_active = Some(i);
            silence = 0;
        } else if start.is_some() {
            silence += 1;
            if silence >= SILENCE_GAP_WINDOWS {
                if let (Some(s), Some(l)) = (start.take(), last_active) {
                    islands.push((s, l + 1));
                }
                silence = 0;
            }
        }
    }
    if let (Some(s), Some(l)) = (start, last_active) {
        islands.push((s, l + 1));
    }
    islands
}

/// Words in a chunk, ignoring bracketed expression tags.
fn spoken_word_count(text: &str) -> usize {
    let mut count = 0usize;
    let mut has_alnum = false;
    let mut in_tag = false;
    for ch in text.chars() {
        if in_tag {
            if ch == ']' {
                in_tag = false;
            }
            continue;
        }
        if ch == '[' {
            in_tag = true;
            continue;
        }
        if ch.is_whitespace() {
            if has_alnum {
                count += 1;
                has_alnum = false;
            }
        } else if ch.is_alphanumeric() {
            has_alnum = true;
        }
    }
    if has_alnum {
        count += 1;
    }
    count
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
fn load_options(
    environment: &chatterbox_rs::ort::environment::Environment,
    threads: usize,
) -> Result<LoadOptions<f32, f32, f32, f32>> {
    Ok(LoadOptions::<f32, f32, f32, f32> {
        lazy_speech_encoder: true,
        speech_encoder_builder_fn: Some(SpeechEncoderBuilder::new(move |env| {
            crate::engine::ort_session_builder(env, threads)
        })),
        token_embedder_session_builder: Some(crate::engine::session_builder(environment, threads)?),
        language_model_session_builder: Some(crate::engine::session_builder(environment, threads)?),
        conditional_decoder_session_builder: Some(crate::engine::session_builder(
            environment,
            threads,
        )?),
        ..Default::default()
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
fn ensure_model_files(models_dir: &Path) -> Result<()> {
    let missing: Vec<&str> = MODEL_FILES
        .iter()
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
