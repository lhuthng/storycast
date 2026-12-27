//! Resemble AI's Chatterbox Turbo, pure Rust on ONNX Runtime.
//!
//! The crate loads four ONNX graphs plus the tokenizer from the engine's
//! `models/` directory and uses the reference clips named in `voices.json`.
//! Conditioning is prepared lazily per voice and reused for every render.

use crate::codec::normalize_loudness;
use anyhow::{bail, Context, Result};
use chatterbox_rs::{
    config, ChatterboxTurbo, GenerateOptions, LoadOptions, ParalinguisticTag, VoiceConditioning,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
/// Keep each request below the tokenizer limit and the ~25-30 s range where
/// Turbo decoding can drift; longer input is split at sentence or clause
/// boundaries.
const MAX_CHUNK_WORDS: usize = 25;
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
    pub voices: BTreeMap<String, ChatterboxVoice>,
    pub default_voice: Option<String>,
}

impl Chatterbox {
    /// Validate the ONNX tree and voice store, then load the four graphs.
    pub fn load(models_dir: &Path, voices_path: &Path, threads: usize) -> Result<Chatterbox> {
        ensure_model_files(models_dir)?;
        let (voices, default_voice) = load_voices(models_dir, voices_path)?;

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
            voices,
            default_voice,
        })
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
        let prefix = expression_prefix(expression)?;
        let key = self.resolve(Some(voice))?.name.clone();
        if self
            .voices
            .get(&key)
            .is_some_and(|v| v.conditioning.is_none())
        {
            let path = self.voices[&key].path.clone();
            let conditioning = self
                .model
                .prepare_voice_from_file(&path)
                .with_context(|| format!("enrolling voice {key:?} from {}", path.display()))?;
            if let Some(v) = self.voices.get_mut(&key) {
                v.conditioning = Some(conditioning);
            }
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

/// Decorative marks used to underline or hide letters (censor marks, zero-width
/// joiners) that the tokenizer would read as stray characters or stall on.
fn is_decorative_mark(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{200B}'..='\u{200D}'
            | '\u{2060}'
            | '\u{FEFF}'
            | '\u{0305}'
            | '\u{0332}'..='\u{0338}'
    )
}

/// Prepare text for the GPT-2 byte-level tokenizer. The prompt makes lines
/// TTS-speakable; this is the engine's backstop for plain ASCII punctuation.
/// Pacing marks that matter, such as `...`, `?!` and CAPITAL emphasis, stay,
/// and an ellipsis before `?` or `!` is dropped so the question/exclamation
/// keeps its intonation.
fn clean_text(text: &str) -> String {
    let stripped: String = text.chars().filter(|c| !is_decorative_mark(*c)).collect();
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return "You need to add some text for me to talk.".into();
    }
    let mut out = trimmed.to_string();
    while out.contains("……") {
        out = out.replace("……", "…");
    }
    while out.contains("…?")
        || out.contains("…!")
        || out.contains("… ?")
        || out.contains("… !")
    {
        out = out
            .replace("…?", "?")
            .replace("…!", "!")
            .replace("… ?", "?")
            .replace("… !", "!");
    }
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    out = out
        .chars()
        .map(|c| if is_dash_punctuation(c) { '-' } else { c })
        .collect();
    for (from, to) in [
        ("…", ", "),
        ("～", ""),
        ("~", ""),
        ("：", ", "),
        ("，", ", "),
        ("。", "."),
        ("！", "!"),
        ("？", "?"),
        ("；", ", "),
        ("、", ", "),
        ("▼", ""),
        (":", ","),
        (" ,", ","),
        ("“", "\""),
        ("”", "\""),
        ("‘", "'"),
        ("’", "'"),
    ] {
        out = out.replace(from, to);
    }
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // A run of commas or a comma before ?/! is a pause, not a spoken comma.
    loop {
        let next = out
            .replace(", ,", ",")
            .replace(",,", ",")
            .replace(", ?", "?")
            .replace(", !", "!")
            .replace(",?", "?")
            .replace(",!", "!");
        if next == out {
            break;
        }
        out = next;
    }
    // Collapse repeated dashes left by stretched or doubled marks.
    let mut collapsed = String::with_capacity(out.len());
    let mut last_dash = false;
    for ch in out.chars() {
        if ch == '-' {
            if last_dash {
                continue;
            }
            last_dash = true;
        } else {
            last_dash = false;
        }
        collapsed.push(ch);
    }
    out = collapsed;
    // A dash touching sentence punctuation is a pause, not a spoken word.
    for mark in ['?', '!', '.', ','] {
        out = out.replace(&format!("-{mark}"), &mark.to_string());
    }
    // A leading dash is a speech marker. A negative number keeps its sign.
    if let Some(rest) = out.strip_prefix('-') {
        let rest = rest.trim_start();
        if !rest.starts_with(|c: char| c.is_ascii_digit()) {
            out = rest.to_string();
        }
    }
    // Strip balanced outer quotes so short dialogue lines don't prompt
    // Chatterbox to hallucinate trailing attribution ("... she said").
    loop {
        let trimmed = out.trim();
        let unwrapped = trimmed
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
        match unwrapped {
            Some(inner) => out = inner.trim().to_string(),
            None => break,
        }
    }
    // A leading ellipsis or stray leading punctuation is never spoken.
    out = out
        .trim_start_matches(|c: char| matches!(c, ',' | '.' | ';' | ':' | '?' | '!') || c.is_whitespace())
        .to_string();
    for mark in [',', '.', '!', '?'] {
        out = out.replace(&format!(" {mark}"), &mark.to_string());
    }
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(first) = out.chars().next() {
        if first.is_lowercase() {
            let upper: String = first.to_uppercase().collect();
            out.replace_range(..first.len_utf8(), &upper);
        }
    }
    if out.is_empty() {
        return "You need to add some text for me to talk.".into();
    }
    if !out.ends_with(['.', '!', '?', '-', ',']) {
        out.push('.');
    }
    out
}

/// Dash punctuation the tokenizer does not know; the prompt writes ASCII `-`.
fn is_dash_punctuation(c: char) -> bool {
    matches!(
        c,
        '‐' | '‑' | '‒' | '–' | '—' | '―' | '−' | '﹘' | '﹣' | '－'
    )
}

/// Validate engine expression directives against Chatterbox's tag vocabulary.
fn expression_prefix(expression: &[String]) -> Result<String> {
    let mut tags = Vec::with_capacity(expression.len());
    for raw in expression {
        let Some(tag) = parse_expression_tag(raw) else {
            bail!("unsupported Chatterbox expression tag {raw:?}");
        };
        tags.push(tag);
    }
    Ok(tags
        .iter()
        .map(ParalinguisticTag::as_str)
        .collect::<Vec<_>>()
        .join(" "))
}

fn parse_expression_tag(tag: &str) -> Option<ParalinguisticTag> {
    Some(match tag {
        "[angry]" => ParalinguisticTag::Angry,
        "[fear]" => ParalinguisticTag::Fear,
        "[surprised]" => ParalinguisticTag::Surprised,
        "[whispering]" => ParalinguisticTag::Whispering,
        "[advertisement]" => ParalinguisticTag::Advertisement,
        "[dramatic]" => ParalinguisticTag::Dramatic,
        "[narration]" => ParalinguisticTag::Narration,
        "[crying]" => ParalinguisticTag::Crying,
        "[happy]" => ParalinguisticTag::Happy,
        "[sarcastic]" => ParalinguisticTag::Sarcastic,
        "[clear throat]" => ParalinguisticTag::ClearThroat,
        "[sigh]" => ParalinguisticTag::Sigh,
        "[shush]" => ParalinguisticTag::Shush,
        "[cough]" => ParalinguisticTag::Cough,
        "[groan]" => ParalinguisticTag::Groan,
        "[sniff]" => ParalinguisticTag::Sniff,
        "[gasp]" => ParalinguisticTag::Gasp,
        "[chuckle]" => ParalinguisticTag::Chuckle,
        "[laugh]" => ParalinguisticTag::Laugh,
        _ => return None,
    })
}

/// Validate client directives before synthesis, so a bad tag is a 400.
pub(crate) fn validate_expression(expression: &[String]) -> Result<()> {
    expression_prefix(expression).map(|_| ())
}

fn expression_input(prefix: &str, chunk: &str) -> String {
    if prefix.is_empty() {
        chunk.to_string()
    } else {
        format!("{prefix} {chunk}")
    }
}

fn tagged_chunks(text: &str, prefix: &str) -> Vec<String> {
    split_chunks(text)
        .into_iter()
        .map(|chunk| expression_input(prefix, &chunk))
        .collect()
}

/// Split cleaned text into model-sized chunks, keeping bracket tags whole and
/// preferring sentence then clause boundaries.
fn split_chunks(text: &str) -> Vec<String> {
    let units = word_units(text);
    if units.is_empty() {
        return vec![text.to_string()];
    }
    let mut sentences: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for unit in units {
        let end = ends_sentence(&unit);
        current.push(unit);
        if end {
            sentences.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        sentences.push(current);
    }
    let mut chunks: Vec<String> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for sentence in sentences {
        if sentence.len() > MAX_CHUNK_WORDS {
            if !current.is_empty() {
                chunks.push(current.join(" "));
                current.clear();
            }
            chunks.extend(split_long_sentence(sentence));
            continue;
        }
        if !current.is_empty() && current.len() + sentence.len() > MAX_CHUNK_WORDS {
            chunks.push(current.join(" "));
            current.clear();
        }
        current.extend(sentence);
    }
    if !current.is_empty() {
        chunks.push(current.join(" "));
    }
    if chunks.is_empty() {
        chunks.push(text.to_string());
    }
    chunks
}

fn word_units(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < text.len() {
        let ch = text[i..].chars().next().unwrap_or(' ');
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        if ch == '[' {
            if let Some(rel) = text[i + 1..].find(']') {
                let mut end = i + 1 + rel + 1;
                while end < text.len() {
                    let next = text[end..].chars().next().unwrap_or(' ');
                    if next.is_whitespace() || next == '[' || next.is_alphanumeric() {
                        break;
                    }
                    end += next.len_utf8();
                }
                out.push(text[i..end].to_string());
                i = end;
                continue;
            }
            out.push("[".into());
            i += 1;
            continue;
        }
        let start = i;
        while i < text.len() {
            let next = text[i..].chars().next().unwrap_or(' ');
            if next.is_whitespace() || next == '[' {
                break;
            }
            i += next.len_utf8();
        }
        if i > start {
            out.push(text[start..i].to_string());
        }
    }
    out
}

fn ends_sentence(unit: &str) -> bool {
    unit.trim_end_matches(['"', '”', '\'', '’', ')', ']'])
        .ends_with(['.', '!', '?'])
}

fn split_long_sentence(units: Vec<String>) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for unit in units {
        if current.len() >= MAX_CHUNK_WORDS {
            let clause = current
                .iter()
                .rposition(|w| {
                    w.trim_end_matches(['"', '”', '\'', '’', ')', ']'])
                        .ends_with([',', ';', ':', '-'])
                })
                .filter(|&i| i + 1 >= MAX_CHUNK_WORDS / 2)
                .map(|i| i + 1);
            let tail = match clause {
                Some(cut) => current.split_off(cut),
                None => Vec::new(),
            };
            chunks.push(current.join(" "));
            current = tail;
        }
        current.push(unit);
    }
    if !current.is_empty() {
        chunks.push(current.join(" "));
    }
    chunks
}

/// Use the requested ONNX thread count when one was passed; otherwise leave the
/// crate's CPU defaults in place.
fn load_options(
    environment: &chatterbox_rs::ort::environment::Environment,
    threads: usize,
) -> Result<LoadOptions<f32, f32, f32, f32>> {
    use chatterbox_rs::ort::session::builder::AutoDevicePolicy;
    let mut options = LoadOptions::<f32, f32, f32, f32>::default();
    let builder = || -> Result<chatterbox_rs::ort::session::builder::SessionBuilder> {
        use chatterbox_rs::ort::session::Session;
        let b = Session::builder(environment).map_err(|e| anyhow::anyhow!("{e}"))?;
        // CPU only: macOS defaults to CoreML, which rejects dynamic shapes in
        // the Turbo graphs.
        let b = b
            .with_auto_device(AutoDevicePolicy::PreferCPU)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if threads == 0 {
            Ok(b)
        } else {
            b.with_intra_threads(threads)
                .map_err(|e| anyhow::anyhow!("{e}"))
        }
    };
    options.speech_encoder_session_builder = Some(builder()?);
    options.token_embedder_session_builder = Some(builder()?);
    options.language_model_session_builder = Some(builder()?);
    options.conditional_decoder_session_builder = Some(builder()?);
    Ok(options)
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
