//! Spatial, modulation, and dynamics SoX effects (reverb, echo, chorus, flanger, phaser, compand).

use std::f64::consts::PI;

use super::*;

struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl CombFilter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0.0; size.max(1)],
            idx: 0,
            filter_store: 0.0,
        }
    }

    #[inline]
    fn tick(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * damp2 + self.filter_store * damp1;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
}

impl AllpassFilter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0.0; size.max(1)],
            idx: 0,
        }
    }

    #[inline]
    fn tick(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = -input + buf_out;
        self.buf[self.idx] = input + buf_out * 0.5;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

pub(super) fn apply_reverb(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
) -> Result<usize, String> {
    let mut i = 0;
    let mut wet_only = false;
    if args.get(i).is_some_and(|&t| t == "-w" || t == "--wet-only") {
        wet_only = true;
        i += 1;
    }

    let mut nums = Vec::new();
    while nums.len() < 6 {
        if let Some(&tok) = args.get(i) {
            if !is_effect(tok) {
                if let Ok(v) = tok.parse::<f64>() {
                    nums.push(v);
                    i += 1;
                    continue;
                }
            }
        }
        break;
    }

    let reverberance = nums.first().copied().unwrap_or(50.0).clamp(0.0, 100.0);
    let hf_damping = nums.get(1).copied().unwrap_or(50.0).clamp(0.0, 100.0);
    let room_scale = nums.get(2).copied().unwrap_or(100.0).clamp(10.0, 200.0);
    let pre_delay_ms = nums.get(4).copied().unwrap_or(0.0).max(0.0);
    let wet_gain_db = nums.get(5).copied().unwrap_or(0.0);

    let sr_scale = (sample_rate as f64 / 44100.0) * (room_scale / 100.0);
    const COMB_TUNINGS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
    const ALLPASS_TUNINGS: [usize; 4] = [556, 441, 341, 225];

    let mut combs: Vec<CombFilter> = COMB_TUNINGS
        .iter()
        .map(|&t| CombFilter::new(((t as f64 * sr_scale).round() as usize).max(1)))
        .collect();
    let mut allpasses: Vec<AllpassFilter> = ALLPASS_TUNINGS
        .iter()
        .map(|&t| AllpassFilter::new(((t as f64 * sr_scale).round() as usize).max(1)))
        .collect();

    let feedback = (0.50 + 0.45 * (reverberance / 100.0)) as f32;
    let damp1 = (0.5 * (hf_damping / 100.0)) as f32;
    let damp2 = 1.0 - damp1;
    let wet_mix = ((0.15 + 0.55 * (reverberance / 100.0)) * db_to_linear(wet_gain_db)) as f32;
    let dry_mix = if wet_only { 0.0f32 } else { 1.0f32 };

    let pre_delay =
        ((pre_delay_ms * 0.001 * sample_rate as f64).round() as usize).min(sample_rate as usize);
    let mut delay_line = vec![0.0f32; pre_delay.max(1)];
    let mut d_idx = 0usize;

    for sample in buf.iter_mut() {
        let dry = *sample;
        let feed = if pre_delay > 0 {
            let delayed = delay_line[d_idx];
            delay_line[d_idx] = dry;
            d_idx = (d_idx + 1) % pre_delay;
            delayed
        } else {
            dry
        };

        let scaled = feed * 0.015;
        let mut acc = 0.0f32;
        for comb in &mut combs {
            acc += comb.tick(scaled, feedback, damp1, damp2);
        }
        for ap in &mut allpasses {
            acc = ap.tick(acc);
        }
        *sample = dry * dry_mix + acc * wet_mix;
    }

    Ok(i)
}

pub(in crate::mix::dsp) fn apply_echo_taps(
    buf: &mut [f32],
    sample_rate: u32,
    gain_in: f64,
    gain_out: f64,
    taps: &[(f64, f64)],
) {
    let src = buf.to_vec();
    let delay_samples: Vec<(usize, f64)> = taps
        .iter()
        .map(|&(ms, decay)| {
            (
                (ms.max(0.0) * 0.001 * sample_rate as f64).round() as usize,
                decay,
            )
        })
        .collect();

    for (n, out) in buf.iter_mut().enumerate() {
        let mut acc = gain_in * (src[n] as f64);
        for &(d, decay) in &delay_samples {
            if n >= d {
                acc += decay * (src[n - d] as f64);
            }
        }
        *out = (acc * gain_out) as f32;
    }
}

pub(super) fn apply_echo(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
) -> Result<usize, String> {
    let mut nums = Vec::new();
    let mut i = 0;
    while let Some(&tok) = args.get(i) {
        if is_effect(tok) {
            break;
        }
        if let Ok(v) = tok.parse::<f64>() {
            nums.push(v);
            i += 1;
        } else {
            break;
        }
    }
    if nums.len() < 4 || !(nums.len() - 2).is_multiple_of(2) {
        return Err("echo requires <gain_in> <gain_out> <delay_ms> <decay> ...".to_owned());
    }
    let gain_in = nums[0];
    let gain_out = nums[1];
    let mut taps = Vec::with_capacity((nums.len() - 2) / 2);
    for &[delay, decay] in nums[2..].as_chunks::<2>().0 {
        taps.push((delay, decay));
    }
    apply_echo_taps(buf, sample_rate, gain_in, gain_out, &taps);
    Ok(i)
}

fn lfo(phase: f64, triangle: bool) -> f64 {
    if triangle {
        let p = phase.rem_euclid(1.0);
        if p < 0.5 {
            4.0 * p - 1.0
        } else {
            3.0 - 4.0 * p
        }
    } else {
        (2.0 * PI * phase).sin()
    }
}

fn read_frac(buf: &[f32], pos: f64) -> f64 {
    if pos < 0.0 || buf.is_empty() {
        return 0.0;
    }
    let idx = pos.floor() as usize;
    if idx >= buf.len() {
        return 0.0;
    }
    let frac = pos - idx as f64;
    let a = buf[idx] as f64;
    let b = buf.get(idx + 1).copied().unwrap_or(0.0) as f64;
    a * (1.0 - frac) + b * frac
}

pub(super) fn apply_chorus(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
) -> Result<usize, String> {
    let mut i = 0;
    let mut raw = Vec::new();
    while let Some(&tok) = args.get(i) {
        if is_effect(tok) {
            break;
        }
        if tok == "-s" || tok == "-t" || tok.parse::<f64>().is_ok() {
            raw.push(tok);
            i += 1;
        } else {
            break;
        }
    }

    let gain_in = raw.first().and_then(|t| t.parse().ok()).unwrap_or(0.7);
    let gain_out = raw.get(1).and_then(|t| t.parse().ok()).unwrap_or(0.9);
    let mut stages = Vec::new();
    let mut k = 2;
    while k + 4 < raw.len() {
        let delay_ms: f64 = raw[k].parse().unwrap_or(40.0);
        let decay: f64 = raw[k + 1].parse().unwrap_or(0.4);
        let speed: f64 = raw[k + 2].parse().unwrap_or(0.5);
        let depth_ms: f64 = raw[k + 3].parse().unwrap_or(2.0);
        let tri = raw[k + 4] == "-t";
        stages.push((delay_ms, decay, speed, depth_ms, tri));
        k += 5;
    }
    if stages.is_empty() {
        stages.push((40.0, 0.4, 0.5, 2.0, false));
    }

    let src = buf.to_vec();
    let sr = sample_rate as f64;
    for (n, out) in buf.iter_mut().enumerate() {
        let t = n as f64 / sr;
        let mut acc = gain_in * src[n] as f64;
        for &(delay_ms, decay, speed, depth_ms, tri) in &stages {
            let mod_ms = delay_ms + depth_ms * 0.5 * (1.0 + lfo(t * speed, tri));
            let pos = n as f64 - mod_ms * 0.001 * sr;
            acc += decay * read_frac(&src, pos);
        }
        *out = (acc * gain_out) as f32;
    }
    Ok(i)
}

pub(super) fn apply_flanger(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
) -> Result<usize, String> {
    let mut i = 0;
    let mut delay_ms = 0.0f64;
    let mut depth_ms = 2.0f64;
    let mut regen = 0.0f64;
    let mut width = 71.0f64;
    let mut speed = 0.5f64;
    let mut tri = false;

    let mut pos_idx = 0usize;
    while let Some(&tok) = args.get(i) {
        if is_effect(tok) || pos_idx >= 8 {
            break;
        }
        match pos_idx {
            0 => {
                let Ok(v) = tok.parse::<f64>() else { break };
                delay_ms = v.max(0.0);
            }
            1 => {
                let Ok(v) = tok.parse::<f64>() else { break };
                depth_ms = v.max(0.0);
            }
            2 => {
                let Ok(v) = tok.parse::<f64>() else { break };
                regen = (v / 100.0).clamp(-0.95, 0.95);
            }
            3 => {
                let Ok(v) = tok.parse::<f64>() else { break };
                width = v.clamp(0.0, 100.0);
            }
            4 => {
                let Ok(v) = tok.parse::<f64>() else { break };
                speed = v.max(0.01);
            }
            5 => {
                if tok == "sin" || tok == "sine" {
                    tri = false;
                } else if tok == "tri" || tok == "triangle" {
                    tri = true;
                } else {
                    break;
                }
            }
            6 => {
                if tok.parse::<f64>().is_err() {
                    break;
                }
            }
            7 => {
                if tok != "lin" && tok != "linear" && tok != "quad" && tok != "quadratic" {
                    break;
                }
            }
            _ => break,
        }
        pos_idx += 1;
        i += 1;
    }

    let sr = sample_rate as f64;
    let max_delay = (((delay_ms + depth_ms + 2.0) * 0.001 * sr).ceil() as usize).max(4);
    let mut ring = vec![0.0f64; max_delay];
    let mut write = 0usize;
    let wet = width / 100.0;
    let dry = 1.0 - wet * 0.5;

    for (n, sample) in buf.iter_mut().enumerate() {
        let x = *sample as f64;
        let t = n as f64 / sr;
        let d_samp = (delay_ms + depth_ms * 0.5 * (1.0 + lfo(t * speed, tri))) * 0.001 * sr;
        let rpos = (write as f64 - d_samp).rem_euclid(max_delay as f64);
        let idx0 = rpos.floor() as usize % max_delay;
        let idx1 = (idx0 + 1) % max_delay;
        let frac = rpos - rpos.floor();
        let delayed = ring[idx0] * (1.0 - frac) + ring[idx1] * frac;

        ring[write] = x + delayed * regen;
        write = (write + 1) % max_delay;
        *sample = (x * dry + delayed * wet * 0.5) as f32;
    }
    Ok(i)
}

pub(super) fn apply_phaser(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
) -> Result<usize, String> {
    let mut i = 0;
    let mut raw = Vec::new();
    while raw.len() < 6 {
        if let Some(&tok) = args.get(i) {
            if !is_effect(tok) && (tok == "-s" || tok == "-t" || tok.parse::<f64>().is_ok()) {
                raw.push(tok);
                i += 1;
                continue;
            }
        }
        break;
    }

    let gain_in = raw.first().and_then(|t| t.parse().ok()).unwrap_or(0.8);
    let gain_out = raw.get(1).and_then(|t| t.parse().ok()).unwrap_or(0.74);
    let delay_ms = raw
        .get(2)
        .and_then(|t| t.parse::<f64>().ok())
        .unwrap_or(3.0)
        .clamp(0.1, 50.0);
    let decay = raw
        .get(3)
        .and_then(|t| t.parse::<f64>().ok())
        .unwrap_or(0.4)
        .clamp(0.0, 0.95);
    let speed = raw
        .get(4)
        .and_then(|t| t.parse::<f64>().ok())
        .unwrap_or(0.5)
        .max(0.01);
    let tri = raw.get(5).is_some_and(|&t| t == "-t");

    let sr = sample_rate as f64;
    let max_delay = ((delay_ms * 0.001 * sr).ceil() as usize + 4).max(4);
    let mut ring = vec![0.0f64; max_delay];
    let mut write = 0usize;

    for (n, sample) in buf.iter_mut().enumerate() {
        let x = *sample as f64;
        let t = n as f64 / sr;
        let d_samp = (0.5 * (1.0 + lfo(t * speed, tri)) * delay_ms * 0.001 * sr).max(1.0);
        let rpos = (write as f64 - d_samp).rem_euclid(max_delay as f64);
        let idx0 = rpos.floor() as usize % max_delay;
        let idx1 = (idx0 + 1) % max_delay;
        let frac = rpos - rpos.floor();
        let delayed = ring[idx0] * (1.0 - frac) + ring[idx1] * frac;

        let y = x * gain_in + delayed * decay;
        ring[write] = y;
        write = (write + 1) % max_delay;
        *sample = (y * gain_out) as f32;
    }
    Ok(i)
}

pub(super) fn apply_compand(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
) -> Result<usize, String> {
    if args.len() < 2 {
        return Err("compand requires <attack,decay> <transfer>".to_owned());
    }
    let times: Vec<f64> = args[0]
        .split(',')
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if times.len() < 2 {
        return Err(format!("bad compand attack,decay: {}", args[0]));
    }
    let attack_s = times[0].max(1e-4);
    let decay_s = times[1].max(1e-4);

    let transfer_str = args[1].split_once(':').map_or(args[1], |(_, rhs)| rhs);
    let mut pts_raw: Vec<f64> = transfer_str
        .split(',')
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if pts_raw.len() < 2 {
        return Err(format!("bad compand transfer curve: {}", args[1]));
    }
    // SoX allows an odd-length list where the final output dB pairs with 0 dB input.
    if !pts_raw.len().is_multiple_of(2) {
        let last_out = pts_raw.pop().unwrap();
        pts_raw.push(0.0);
        pts_raw.push(last_out);
    }
    let mut curve: Vec<(f64, f64)> = pts_raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[a, b]| (a, b))
        .collect();
    curve.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut i = 2;
    let mut makeup_db = 0.0f64;
    for slot in 0..3 {
        if let Some(&tok) = args.get(i) {
            if !is_effect(tok) {
                if let Ok(v) = tok.parse::<f64>() {
                    if slot == 0 {
                        makeup_db = v;
                    }
                    i += 1;
                    continue;
                }
            }
        }
        break;
    }

    let sr = sample_rate as f64;
    let attack_coeff = (-1.0 / (attack_s * sr)).exp();
    let decay_coeff = (-1.0 / (decay_s * sr)).exp();
    let mut env = 0.0f64;

    for sample in buf.iter_mut() {
        let level = (*sample as f64).abs();
        if level > env {
            env = attack_coeff * env + (1.0 - attack_coeff) * level;
        } else {
            env = decay_coeff * env + (1.0 - decay_coeff) * level;
        }
        let in_db = if env > 1e-9 {
            20.0 * env.log10()
        } else {
            -180.0
        };
        let out_db = eval_curve(&curve, in_db);
        // Anchor below the lowest knee so near-silence doesn't get huge makeup gain.
        let ref_db = in_db.max(curve[0].0);
        let gain_db = (out_db - ref_db + makeup_db).clamp(-60.0, 24.0);
        let gain = db_to_linear(gain_db);
        *sample = (*sample as f64 * gain) as f32;
    }
    Ok(i)
}

fn eval_curve(curve: &[(f64, f64)], x: f64) -> f64 {
    if x <= curve[0].0 {
        return curve[0].1;
    }
    if x >= curve[curve.len() - 1].0 {
        return curve[curve.len() - 1].1;
    }
    for w in curve.windows(2) {
        if x >= w[0].0 && x <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-9);
            let t = (x - w[0].0) / span;
            return w[0].1 + t * (w[1].1 - w[0].1);
        }
    }
    x
}
