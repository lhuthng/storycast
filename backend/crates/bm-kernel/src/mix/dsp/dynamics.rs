//! Sidechain ducking, EBU R128 loudness normalization, lookahead limiter, looping, fades, and mixing.

use std::collections::VecDeque;

use ebur128::{EbuR128, Mode};

use super::db_to_linear;

/// Sidechain compressor matching FFmpeg `sidechaincompress`: tracks the smoothed
/// envelope of `key` and attenuates `under` by `ratio` when the envelope exceeds `threshold`.
pub(crate) fn sidechain_compress(
    under: &mut [f32],
    key: &[f32],
    sample_rate: u32,
    threshold: f64,
    ratio: f64,
    attack_ms: f64,
    release_ms: f64,
) {
    if under.is_empty() || key.is_empty() || sample_rate == 0 || threshold <= 0.0 || ratio <= 1.0 {
        return;
    }

    let sr = sample_rate as f64;
    let attack_coeff = (-1.0 / ((attack_ms.max(0.01) * 0.001) * sr)).exp();
    let release_coeff = (-1.0 / ((release_ms.max(0.01) * 0.001) * sr)).exp();
    let exp = 1.0 / ratio - 1.0;

    let mut env = 0.0f64;
    for (i, sample) in under.iter_mut().enumerate() {
        let key_level = key.get(i).copied().unwrap_or(0.0).abs() as f64;
        if key_level > env {
            env = attack_coeff * env + (1.0 - attack_coeff) * key_level;
        } else {
            env = release_coeff * env + (1.0 - release_coeff) * key_level;
        }
        if env > threshold {
            let gain = (env / threshold).powf(exp);
            *sample = (*sample as f64 * gain) as f32;
        }
    }
}

/// Normalizes integrated loudness to `target_lufs` via EBU R128 (clamping max
/// boost to +24 dB) and applies a 5 ms lookahead / 100 ms release brickwall limiter.
pub(crate) fn loudnorm_and_limit(
    samples: &mut [f32],
    sample_rate: u32,
    target_lufs: f64,
    peak_db: f64,
) {
    if samples.is_empty() || sample_rate == 0 {
        return;
    }

    if let Ok(mut ebu) = EbuR128::new(1, sample_rate, Mode::I) {
        if ebu.add_frames_f32(samples).is_ok() {
            if let Ok(lufs) = ebu.loudness_global() {
                if lufs.is_finite() && lufs > -70.0 {
                    let gain_db = (target_lufs - lufs).clamp(-60.0, 24.0);
                    let gain = db_to_linear(gain_db) as f32;
                    for s in samples.iter_mut() {
                        *s *= gain;
                    }
                }
            }
        }
    }

    let ceiling = db_to_linear(peak_db);
    if ceiling <= 0.0 || !ceiling.is_finite() {
        return;
    }

    let sr = sample_rate as f64;
    let lookahead = ((0.005 * sr).round() as usize).max(1);
    let attack_coeff = (-3.0 / (0.005 * sr).max(1.0)).exp();
    let release_coeff = (-1.0 / (0.100 * sr).max(1.0)).exp();

    let n = samples.len();
    let raw_gain: Vec<f64> = samples
        .iter()
        .map(|&s| {
            let a = (s as f64).abs();
            if a > ceiling {
                ceiling / a
            } else {
                1.0
            }
        })
        .collect();

    // Sliding-window minimum over [i, min(n, i + lookahead)) in O(n).
    let mut deque: VecDeque<usize> = VecDeque::with_capacity(lookahead + 1);
    let mut window_end = 0usize;
    let mut gain = 1.0f64;

    for i in 0..n {
        let target_end = (i + lookahead).min(n);
        while window_end < target_end {
            let v = raw_gain[window_end];
            while let Some(&back) = deque.back() {
                if raw_gain[back] >= v {
                    deque.pop_back();
                } else {
                    break;
                }
            }
            deque.push_back(window_end);
            window_end += 1;
        }
        while let Some(&front) = deque.front() {
            if front < i {
                deque.pop_front();
            } else {
                break;
            }
        }

        let la_target = deque.front().map_or(1.0, |&idx| raw_gain[idx]);
        if la_target < gain {
            gain = attack_coeff * gain + (1.0 - attack_coeff) * la_target;
        } else {
            gain = release_coeff * gain + (1.0 - release_coeff) * la_target;
        }
        // Guarantee brickwall ceiling even on sudden transients.
        gain = gain.min(raw_gain[i]);

        samples[i] = (samples[i] as f64 * gain).clamp(-ceiling, ceiling) as f32;
    }
}

/// Loops `clip` with a triangular crossfade of `xfade_samples` to fill `target_len`.
pub(crate) fn crossfade_loop(clip: &[f32], target_len: usize, xfade_samples: usize) -> Vec<f32> {
    if target_len == 0 {
        return Vec::new();
    }
    if clip.is_empty() {
        return vec![0.0; target_len];
    }
    if clip.len() >= target_len {
        return clip[..target_len].to_vec();
    }

    let xfade = xfade_samples.min(clip.len() / 2);
    let mut out = vec![0.0f32; target_len];

    if xfade == 0 {
        let mut pos = 0;
        while pos < target_len {
            let copy = clip.len().min(target_len - pos);
            out[pos..pos + copy].copy_from_slice(&clip[..copy]);
            pos += copy;
        }
        return out;
    }

    let stride = clip.len() - xfade;
    let first = clip.len().min(target_len);
    out[..first].copy_from_slice(&clip[..first]);

    let mut pos = stride;
    while pos < target_len {
        let overlap = xfade.min(target_len - pos);
        for i in 0..overlap {
            let t = (i as f32 + 0.5) / xfade as f32;
            out[pos + i] = out[pos + i] * (1.0 - t) + clip[i] * t;
        }
        let body_start = pos + overlap;
        if body_start < target_len {
            let body_len = (clip.len() - overlap).min(target_len - body_start);
            out[body_start..body_start + body_len]
                .copy_from_slice(&clip[overlap..overlap + body_len]);
        }
        pos += stride;
    }

    out
}

/// Applies linear fade-in and fade-out ramps in place.
pub(crate) fn apply_fades(buf: &mut [f32], fade_in_samples: usize, fade_out_samples: usize) {
    let len = buf.len();
    if len == 0 {
        return;
    }
    let fade_in = fade_in_samples.min(len);
    for (i, s) in buf.iter_mut().take(fade_in).enumerate() {
        *s *= i as f32 / fade_in as f32;
    }
    let fade_out = fade_out_samples.min(len);
    for i in 0..fade_out {
        buf[len - 1 - i] *= i as f32 / fade_out as f32;
    }
}

/// Adds `src` into `dest` starting at `offset_samples`, truncating at `dest.len()`.
pub(crate) fn mix_into(dest: &mut [f32], src: &[f32], offset_samples: usize) {
    if offset_samples >= dest.len() {
        return;
    }
    let count = src.len().min(dest.len() - offset_samples);
    for i in 0..count {
        dest[offset_samples + i] += src[i];
    }
}
