//! Pure-Rust chapter mixer: sequential stateful `ScoreStreamer` (for live
//! `AudioWorklet` / desktop streaming) and `render_offline` (two-pass EBU R128).

use std::collections::HashMap;

use crate::dsp;
use crate::format::{FxEngine, Score, TrackKind};
use crate::resolve::{PlaybackControls, ResolvedCue, ResolvedSpeech, ResolvedTimeline};

/// Provides decoded mono `f32` PCM at `score.meta.sample_rate` for a `POOL` index.
pub trait AssetPcmProvider {
    fn get_pcm(&self, pool_index: u16) -> Option<&[f32]>;
}

impl AssetPcmProvider for HashMap<u16, Vec<f32>> {
    fn get_pcm(&self, pool_index: u16) -> Option<&[f32]> {
        self.get(&pool_index).map(Vec::as_slice)
    }
}

fn sec_to_samples(secs: f64, sr: u32) -> usize {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    (secs * sr as f64).round() as usize
}

/// Evaluates a crossfade-looped clip at sample position `pos` without allocating
/// the full target duration buffer.
pub fn sample_crossfade_loop(clip: &[f32], pos: usize, xfade_samples: usize) -> f32 {
    let n = clip.len();
    if n == 0 {
        return 0.0;
    }
    let xf = xfade_samples.min(n / 2);
    if xf == 0 {
        return clip[pos % n];
    }
    let step = n - xf;
    if pos < step {
        return clip[pos];
    }
    let rel = pos - step;
    let within = rel % step;
    if within < xf {
        let frac = (within as f32 + 0.5) / xf as f32;
        clip[step + within] * (1.0 - frac) + clip[within] * frac
    } else {
        clip[within]
    }
}

fn process_speech_pcm(
    score: &Score,
    slice: &ResolvedSpeech,
    raw: &[f32],
    sr: u32,
) -> Result<Vec<f32>, String> {
    let mut samples = raw.to_vec();
    if (slice.speed - 1.0).abs() > 1e-6 {
        samples = dsp::apply_atempo(&samples, sr, slice.speed);
    }
    if let Some(idx) = slice.fx_ffmpeg {
        if let Some(fx) = score.fx_table.get(idx as usize) {
            if fx.engine == FxEngine::Ffmpeg && !fx.raw.trim().is_empty() {
                samples = dsp::apply_ffmpeg_voice_filter(&samples, sr, &fx.raw)?;
            }
        }
    }
    if let Some(idx) = slice.fx_sox {
        if let Some(fx) = score.fx_table.get(idx as usize) {
            if fx.engine == FxEngine::Sox && !fx.raw.trim().is_empty() {
                samples = dsp::apply_sox_chain(&samples, sr, &fx.raw)?;
            }
        }
    }
    if (slice.gain_linear - 1.0).abs() > 1e-6 {
        let g = slice.gain_linear as f32;
        for s in &mut samples {
            *s *= g;
        }
    }
    let target = sec_to_samples(slice.dur_s, sr);
    samples.resize(target, 0.0);
    let fi = sec_to_samples(slice.fade_in_s, sr).min(target / 2);
    let fo = sec_to_samples(slice.fade_out_s, sr).min(target / 2);
    dsp::apply_fades(&mut samples, fi, fo);
    Ok(samples)
}

fn cue_gain_at(cue: &ResolvedCue, local_sample: usize, sr: u32) -> f32 {
    let base = cue.base_gain as f32;
    match cue.track {
        TrackKind::Hit => {
            if let Some(tf) = cue.tail_from_s {
                let split = sec_to_samples(tf, sr);
                if local_sample < split {
                    base
                } else {
                    (cue.base_gain * cue.tail_gain) as f32
                }
            } else {
                base
            }
        }
        TrackKind::Music => {
            let lift = cue.base_gain * cue.pause_gain;
            let delta = lift - cue.base_gain;
            if delta.abs() < 1e-9 || cue.ramp_s <= 0.0 || cue.pauses.is_empty() {
                base
            } else {
                let t = local_sample as f64 / sr as f64;
                let inv_ramp = 1.0 / cue.ramp_s;
                let mut g = cue.base_gain;
                for &(lo, hi) in &cue.pauses {
                    let up = ((t - lo) * inv_ramp).clamp(0.0, 1.0);
                    let down = ((t - hi) * inv_ramp).clamp(0.0, 1.0);
                    g += delta * (up - down);
                }
                g as f32
            }
        }
        TrackKind::Bed => base,
    }
}

fn fade_envelope(local: usize, target: usize, fi: usize, fo: usize) -> f32 {
    let mut g = 1.0_f32;
    if fi > 0 && local < fi {
        g *= local as f32 / fi as f32;
    }
    if fo > 0 && local + fo >= target {
        let rem = target.saturating_sub(local);
        g *= rem as f32 / fo as f32;
    }
    g
}

fn eval_cue_sample(cue: &ResolvedCue, raw: &[f32], local: usize, target: usize, sr: u32) -> f32 {
    if raw.is_empty() || local >= target || cue.base_gain == 0.0 {
        return 0.0;
    }
    let sample = if cue.track != TrackKind::Hit && raw.len() < target {
        if cue.looped {
            let xfade = sec_to_samples(cue.loop_xfade_s, sr).min(raw.len() / 4);
            sample_crossfade_loop(raw, local, xfade)
        } else if local < raw.len() {
            let fo = sec_to_samples(cue.oneshot_out_s, sr).min(raw.len() / 2);
            raw[local] * fade_envelope(local, raw.len(), 0, fo)
        } else {
            0.0
        }
    } else if local < raw.len() {
        raw[local]
    } else {
        0.0
    };
    let fi = sec_to_samples(cue.fade_in_s, sr).min(target / 2);
    let fo = sec_to_samples(cue.fade_out_s, sr).min(target / 2);
    sample * cue_gain_at(cue, local, sr) * fade_envelope(local, target, fi, fo)
}

/// Offline full-chapter render including two-pass integrated EBU R128 loudness
/// normalization and peak limiting (matches `bm-kernel/src/mix/render.rs`).
pub fn render_offline(
    score: &Score,
    controls: &PlaybackControls,
    provider: &dyn AssetPcmProvider,
) -> Result<Vec<f32>, String> {
    let tl = score.resolve(controls);
    let sr = tl.sample_rate;
    let total_samples = sec_to_samples(tl.total_s, sr);
    let mut voice = vec![0.0_f32; total_samples];
    let mut bed = vec![0.0_f32; total_samples];
    let mut music = vec![0.0_f32; total_samples];
    let mut hit = vec![0.0_f32; total_samples];

    for slice in &tl.speech {
        let raw = provider
            .get_pcm(slice.asset)
            .ok_or_else(|| format!("missing speech asset pool[{}]", slice.asset))?;
        let buf = process_speech_pcm(score, slice, raw, sr)?;
        dsp::mix_into(&mut voice, &buf, sec_to_samples(slice.start_s, sr));
    }

    for cue in &tl.cues {
        if cue.base_gain == 0.0 {
            continue;
        }
        let raw = provider
            .get_pcm(cue.asset)
            .ok_or_else(|| format!("missing cue asset pool[{}]", cue.asset))?;
        let dur_s = (cue.play_end_s - cue.start_s).max(0.0);
        let target = sec_to_samples(dur_s, sr);
        if target == 0 {
            continue;
        }
        let mut buf = vec![0.0_f32; target];
        for (i, out) in buf.iter_mut().enumerate() {
            *out = eval_cue_sample(cue, raw, i, target, sr);
        }
        let offset = sec_to_samples(cue.start_s, sr);
        match cue.track {
            TrackKind::Bed => dsp::mix_into(&mut bed, &buf, offset),
            TrackKind::Music => dsp::mix_into(&mut music, &buf, offset),
            TrackKind::Hit => dsp::mix_into(&mut hit, &buf, offset),
        }
    }

    let mut under = bed;
    for (u, m) in under.iter_mut().zip(music.iter()) {
        *u += *m;
    }
    let mut key = voice.clone();
    let head_key = score.duck.head_key_milli as f64 / 1000.0;
    if let Some(title_end) = tl.title_end_s.filter(|&t| t > 0.0) {
        if (head_key - 1.0).abs() > 1e-9 {
            let cut = sec_to_samples(title_end, sr).min(key.len());
            let scale = head_key as f32;
            for s in &mut key[..cut] {
                *s *= scale;
            }
        }
    }

    let threshold = score.duck.threshold_milli as f64 / 1000.0;
    let ratio = score.duck.ratio_milli as f64 / 1000.0;
    dsp::sidechain_compress(
        &mut under,
        &key,
        sr,
        threshold,
        ratio,
        f64::from(score.duck.attack_ms),
        f64::from(score.duck.release_ms),
    );

    let mut mixed = voice;
    for i in 0..mixed.len() {
        mixed[i] += under[i] + hit[i];
    }
    let target_lufs = score.meta.loudness_target_cb as f64 / 100.0;
    let peak_db = score.meta.peak_db_cb as f64 / 100.0;
    dsp::loudnorm_and_limit(&mut mixed, sr, target_lufs, peak_db);
    Ok(mixed)
}

/// Sequential stateful streaming mixer for live playback (`AudioWorklet` / desktop).
/// Uses fixed target gain + realtime limiter instead of two-pass EBU R128.
pub struct ScoreStreamer {
    score: Score,
    controls: PlaybackControls,
    timeline: ResolvedTimeline,
    cursor: usize,
    total_samples: usize,
    duck_env: f64,
    limiter_gain: f64,
    speech_cache: HashMap<usize, Vec<f32>>,
}

impl ScoreStreamer {
    pub fn new(score: Score, controls: PlaybackControls) -> Self {
        let timeline = score.resolve(&controls);
        let total_samples = sec_to_samples(timeline.total_s, timeline.sample_rate);
        Self {
            score,
            controls,
            timeline,
            cursor: 0,
            total_samples,
            duck_env: 0.0,
            limiter_gain: 1.0,
            speech_cache: HashMap::new(),
        }
    }

    pub fn timeline(&self) -> &ResolvedTimeline {
        &self.timeline
    }

    pub fn cursor_samples(&self) -> usize {
        self.cursor
    }

    pub fn total_samples(&self) -> usize {
        self.total_samples
    }

    pub fn is_finished(&self) -> bool {
        self.cursor >= self.total_samples
    }

    /// Updates live playback controls (SFX toggle, gains, pause scale) in <1 ms.
    pub fn set_controls(&mut self, controls: PlaybackControls) {
        if self.controls == controls {
            return;
        }
        self.controls = controls;
        self.timeline = self.score.resolve(&controls);
        self.total_samples = sec_to_samples(self.timeline.total_s, self.timeline.sample_rate);
        self.cursor = self.cursor.min(self.total_samples);
    }

    /// Seeks to `target_ms`, resetting stateful ducking/limiter and silently
    /// pre-rolling up to 500 ms so envelopes are warmed up with zero click.
    pub fn seek(&mut self, target_ms: u32, provider: &dyn AssetPcmProvider) {
        let sr = self.timeline.sample_rate;
        let target = sec_to_samples(target_ms as f64 / 1000.0, sr).min(self.total_samples);
        let preroll = (sr as usize / 2).min(target);
        self.cursor = target - preroll;
        self.duck_env = 0.0;
        self.limiter_gain = 1.0;

        if preroll > 0 {
            let mut scratch = vec![0.0_f32; 512];
            let mut left = preroll;
            while left > 0 {
                let n = left.min(scratch.len());
                let written = self.process_block(&mut scratch[..n], provider);
                if written == 0 {
                    break;
                }
                left = left.saturating_sub(written);
            }
        }
        self.cursor = target;
    }

    /// Renders the next sequential block of mono `f32` samples.
    /// Returns the number of samples written (0 when finished).
    pub fn process_block(&mut self, out: &mut [f32], provider: &dyn AssetPcmProvider) -> usize {
        if self.cursor >= self.total_samples || out.is_empty() {
            out.fill(0.0);
            return 0;
        }
        let n = out.len().min(self.total_samples - self.cursor);
        let block_start = self.cursor;
        let block_end = block_start + n;
        let sr = self.timeline.sample_rate;

        let mut voice = vec![0.0_f32; n];
        let mut under = vec![0.0_f32; n];
        let mut hit = vec![0.0_f32; n];

        // 1. Speech slices overlapping [block_start, block_end).
        for idx in 0..self.timeline.speech.len() {
            let slice = &self.timeline.speech[idx];
            let s_start = sec_to_samples(slice.start_s, sr);
            let s_len = sec_to_samples(slice.dur_s, sr);
            let s_end = s_start + s_len;
            if s_end <= block_start {
                self.speech_cache.remove(&idx);
                continue;
            }
            if s_start >= block_end {
                continue;
            }
            if !self.speech_cache.contains_key(&idx) {
                if let Some(raw) = provider.get_pcm(slice.asset) {
                    if let Ok(proc_buf) = process_speech_pcm(&self.score, slice, raw, sr) {
                        self.speech_cache.insert(idx, proc_buf);
                    }
                }
            }
            if let Some(buf) = self.speech_cache.get(&idx) {
                let lo = block_start.max(s_start);
                let hi = block_end.min(s_start + buf.len());
                for pos in lo..hi {
                    voice[pos - block_start] += buf[pos - s_start];
                }
            }
        }

        // 2. Accompaniment cues overlapping [block_start, block_end).
        for cue in &self.timeline.cues {
            if cue.base_gain == 0.0 {
                continue;
            }
            let c_start = sec_to_samples(cue.start_s, sr);
            let target = sec_to_samples((cue.play_end_s - cue.start_s).max(0.0), sr);
            let c_end = c_start + target;
            if c_end <= block_start || c_start >= block_end || target == 0 {
                continue;
            }
            let Some(raw) = provider.get_pcm(cue.asset) else {
                continue;
            };
            let lo = block_start.max(c_start);
            let hi = block_end.min(c_end);
            let dst = match cue.track {
                TrackKind::Bed | TrackKind::Music => &mut under,
                TrackKind::Hit => &mut hit,
            };
            for pos in lo..hi {
                dst[pos - block_start] += eval_cue_sample(cue, raw, pos - c_start, target, sr);
            }
        }

        // 3. Stateful causal sidechain ducking + realtime peak limiter.
        let threshold = self.score.duck.threshold_milli as f64 / 1000.0;
        let ratio = self.score.duck.ratio_milli as f64 / 1000.0;
        let duck_active = threshold > 0.0 && ratio > 1.0;
        let attack_c = (-1.0 / (self.score.duck.attack_ms.max(1) as f64 * 0.001 * sr as f64)).exp();
        let release_c =
            (-1.0 / (self.score.duck.release_ms.max(1) as f64 * 0.001 * sr as f64)).exp();
        let head_key_cut = self
            .timeline
            .title_end_s
            .filter(|&t| t > 0.0)
            .map(|t| sec_to_samples(t, sr))
            .unwrap_or(0);
        let head_key_scale = self.score.duck.head_key_milli as f64 / 1000.0;

        let peak_limit = 10.0_f64.powf((self.score.meta.peak_db_cb as f64 / 100.0) / 20.0);
        let lim_release = (-1.0 / (0.100 * sr as f64)).exp();

        for i in 0..n {
            let abs_pos = block_start + i;
            let v = voice[i] as f64;
            let key_v = if abs_pos < head_key_cut {
                (v * head_key_scale).abs()
            } else {
                v.abs()
            };
            let mut u = under[i] as f64;
            if duck_active {
                let coeff = if key_v > self.duck_env {
                    attack_c
                } else {
                    release_c
                };
                self.duck_env = coeff * self.duck_env + (1.0 - coeff) * key_v;
                if self.duck_env > threshold {
                    let gain = (threshold / self.duck_env).powf(1.0 - 1.0 / ratio);
                    u *= gain;
                }
            }
            let sum = v + u + hit[i] as f64;
            let abs_sum = sum.abs();
            let needed = if abs_sum > peak_limit {
                peak_limit / abs_sum
            } else {
                1.0
            };
            if needed < self.limiter_gain {
                self.limiter_gain = needed;
            } else {
                self.limiter_gain =
                    lim_release * self.limiter_gain + (1.0 - lim_release) * needed;
            }
            out[i] = (sum * self.limiter_gain) as f32;
        }

        if n < out.len() {
            out[n..].fill(0.0);
        }
        self.cursor = block_end;
        n
    }
}

/// Pure-Rust mono 16-bit PCM WAV encoder (WASM-safe client-side bounce).
pub fn encode_wav_s16_bytes(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}
