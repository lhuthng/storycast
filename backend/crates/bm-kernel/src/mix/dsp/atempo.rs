//! WSOLA (Waveform Similarity Overlap-Add) time-stretch without pitch shift.

use std::f64::consts::PI;

/// Time-stretches `samples` by `speed` (> 1.0 faster/shorter, < 1.0 slower/longer)
/// while preserving pitch via WSOLA.
pub(crate) fn apply_atempo(samples: &[f32], sample_rate: u32, speed: f64) -> Vec<f32> {
    if samples.is_empty() || sample_rate == 0 || !speed.is_finite() || speed <= 0.0 {
        return samples.to_vec();
    }
    if (speed - 1.0).abs() < 1e-6 {
        return samples.to_vec();
    }

    let target_len = ((samples.len() as f64) / speed).round().max(1.0) as usize;

    // 25 ms even window with 50% overlap (periodic Hann has exact COLA = 1.0).
    let win_len = (((sample_rate as f64 * 0.025).round() as usize).max(64)) & !1;
    let half = win_len / 2;

    if samples.len() < win_len {
        return linear_resample(samples, target_len);
    }

    let search = (half / 2).max(16);
    let stride = (half / 128).clamp(1, 4);

    let window: Vec<f32> = (0..win_len)
        .map(|i| (0.5 * (1.0 - (2.0 * PI * i as f64 / win_len as f64).cos())) as f32)
        .collect();

    let mut out = vec![0.0f32; target_len + win_len];
    let mut norm = vec![0.0f32; target_len + win_len];

    let max_in_start = samples.len() - win_len;
    let mut prev_in: usize = 0;
    let mut out_pos: usize = 0;

    while out_pos < target_len {
        let in_start = if out_pos == 0 {
            0
        } else {
            let nom = ((out_pos as f64) * speed).round() as isize;
            let natural = prev_in + half;
            let lo = (nom - search as isize).clamp(0, max_in_start as isize) as usize;
            let hi = (nom + search as isize).clamp(0, max_in_start as isize) as usize;

            if natural + half <= samples.len() && lo < hi {
                best_offset(samples, natural, lo, hi, half, stride)
            } else {
                nom.clamp(0, max_in_start as isize) as usize
            }
        };

        for i in 0..win_len {
            let w = window[i];
            out[out_pos + i] += samples[in_start + i] * w;
            norm[out_pos + i] += w;
        }

        prev_in = in_start;
        out_pos += half;
    }

    out.truncate(target_len);
    for (s, &n) in out.iter_mut().zip(norm.iter()) {
        if n > 1e-6 {
            *s /= n;
        }
    }
    out
}

fn best_offset(
    samples: &[f32],
    natural: usize,
    lo: usize,
    hi: usize,
    cmp_len: usize,
    stride: usize,
) -> usize {
    let mut best_pos = lo;
    let mut best_score = f32::NEG_INFINITY;

    let mut nat_energy = 0.0f32;
    let mut i = 0;
    while i < cmp_len {
        let v = samples[natural + i];
        nat_energy += v * v;
        i += stride;
    }
    if nat_energy < 1e-12 {
        return (lo + hi) / 2;
    }

    for cand in lo..=hi {
        let mut dot = 0.0f32;
        let mut cand_energy = 0.0f32;
        let mut j = 0;
        while j < cmp_len {
            let a = samples[natural + j];
            let b = samples[cand + j];
            dot += a * b;
            cand_energy += b * b;
            j += stride;
        }
        let denom = (nat_energy * cand_energy).sqrt();
        let score = if denom > 1e-12 { dot / denom } else { 0.0 };
        if score > best_score {
            best_score = score;
            best_pos = cand;
        }
    }
    best_pos
}

fn linear_resample(samples: &[f32], target_len: usize) -> Vec<f32> {
    if samples.len() == 1 {
        return vec![samples[0]; target_len];
    }
    let scale = (samples.len() - 1) as f64 / (target_len.saturating_sub(1).max(1)) as f64;
    (0..target_len)
        .map(|i| {
            let pos = i as f64 * scale;
            let idx = (pos.floor() as usize).min(samples.len() - 2);
            let frac = (pos - idx as f64) as f32;
            samples[idx] * (1.0 - frac) + samples[idx + 1] * frac
        })
        .collect()
}
