//! FFmpeg comma-separated voice filter chain parser and DSP executor.

use super::biquad::Biquad;
use super::db_to_linear;
use super::sox::apply_echo_taps;

const DEFAULT_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// Applies a comma-separated FFmpeg audio filter chain to mono `samples`.
pub(crate) fn apply_ffmpeg_voice_filter(
    samples: &[f32],
    sample_rate: u32,
    filter: &str,
) -> Result<Vec<f32>, String> {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return Ok(samples.to_vec());
    }
    if sample_rate == 0 {
        return Err("sample_rate must be > 0".to_owned());
    }

    let mut buf = samples.to_vec();
    for raw in trimmed.split(',') {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        let (name, args) = match part.split_once('=') {
            Some((n, a)) => (n.trim(), a.trim()),
            None => (part, ""),
        };
        match name {
            "anull" => {}
            "highpass" => apply_pass(&mut buf, sample_rate, args, true)?,
            "lowpass" => apply_pass(&mut buf, sample_rate, args, false)?,
            "volume" => apply_volume(&mut buf, args)?,
            "aecho" => apply_aecho(&mut buf, sample_rate, args)?,
            "equalizer" => apply_equalizer(&mut buf, sample_rate, args)?,
            "bass" => apply_shelf(&mut buf, sample_rate, args, true)?,
            "treble" => apply_shelf(&mut buf, sample_rate, args, false)?,
            other => return Err(format!("unknown ffmpeg voice filter: {other}")),
        }
    }
    Ok(buf)
}

fn parse_kv(args: &str) -> Vec<(Option<&str>, &str)> {
    if args.is_empty() {
        return Vec::new();
    }
    args.split(':')
        .map(|item| match item.split_once('=') {
            Some((k, v)) => (Some(k.trim()), v.trim()),
            None => (None, item.trim()),
        })
        .collect()
}

fn width_to_q(width: f64, width_type: &str, freq: f64) -> f64 {
    match width_type {
        "q" => width.max(0.05),
        "o" => {
            let r = 2.0_f64.powf(width);
            (r.sqrt() / (r - 1.0).max(1e-6)).max(0.05)
        }
        "h" => (freq / width.max(1.0)).max(0.05),
        "k" => (freq / (width * 1000.0).max(1.0)).max(0.05),
        _ => width.max(0.05),
    }
}

fn apply_pass(
    buf: &mut [f32],
    sample_rate: u32,
    args: &str,
    is_highpass: bool,
) -> Result<(), String> {
    let mut freq = if is_highpass { 200.0 } else { 500.0 };
    let mut width = DEFAULT_Q;
    let mut width_type = "q";

    for (idx, (k, v)) in parse_kv(args).into_iter().enumerate() {
        match k {
            Some("f" | "frequency") => {
                freq = v.parse().map_err(|_| format!("bad frequency: {v}"))?;
            }
            Some("w" | "width") => {
                width = v.parse().map_err(|_| format!("bad width: {v}"))?;
            }
            Some("t" | "width_type") => width_type = v,
            Some("p" | "poles" | "m" | "mix" | "c" | "channels" | "n" | "normalize") => {}
            None if idx == 0 => {
                freq = v.parse().map_err(|_| format!("bad frequency: {v}"))?;
            }
            _ => {}
        }
    }

    let q = width_to_q(width, width_type, freq);
    let mut filt = if is_highpass {
        Biquad::highpass(freq, q, sample_rate)
    } else {
        Biquad::lowpass(freq, q, sample_rate)
    };
    filt.process_in_place(buf);
    Ok(())
}

fn apply_volume(buf: &mut [f32], args: &str) -> Result<(), String> {
    let mut expr = args;
    for (k, v) in parse_kv(args) {
        if matches!(k, Some("volume") | None) {
            expr = v;
            break;
        }
    }
    let scale = if let Some(db_str) = expr.strip_suffix("dB").or_else(|| expr.strip_suffix("db")) {
        let db: f64 = db_str
            .trim()
            .parse()
            .map_err(|_| format!("bad volume dB: {expr}"))?;
        db_to_linear(db) as f32
    } else {
        let lin: f64 = expr
            .parse()
            .map_err(|_| format!("bad volume value: {expr}"))?;
        lin as f32
    };
    for s in buf.iter_mut() {
        *s *= scale;
    }
    Ok(())
}

fn apply_aecho(buf: &mut [f32], sample_rate: u32, args: &str) -> Result<(), String> {
    let mut gain_in = 0.6f64;
    let mut gain_out = 0.3f64;
    let mut delays_str = "1000";
    let mut decays_str = "0.5";

    for (idx, (k, v)) in parse_kv(args).into_iter().enumerate() {
        match k {
            Some("in_gain") => gain_in = v.parse().map_err(|_| format!("bad in_gain: {v}"))?,
            Some("out_gain") => gain_out = v.parse().map_err(|_| format!("bad out_gain: {v}"))?,
            Some("delays") => delays_str = v,
            Some("decays") => decays_str = v,
            None => match idx {
                0 => gain_in = v.parse().map_err(|_| format!("bad in_gain: {v}"))?,
                1 => gain_out = v.parse().map_err(|_| format!("bad out_gain: {v}"))?,
                2 => delays_str = v,
                3 => decays_str = v,
                _ => {}
            },
            _ => {}
        }
    }

    let delays: Vec<f64> = delays_str
        .split('|')
        .map(|s| s.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("bad aecho delays: {delays_str}"))?;
    let decays: Vec<f64> = decays_str
        .split('|')
        .map(|s| s.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("bad aecho decays: {decays_str}"))?;

    let taps: Vec<(f64, f64)> = delays.into_iter().zip(decays).collect();
    if taps.is_empty() {
        return Err("aecho requires at least one delay and decay".to_owned());
    }
    apply_echo_taps(buf, sample_rate, gain_in, gain_out, &taps);
    Ok(())
}

fn apply_equalizer(buf: &mut [f32], sample_rate: u32, args: &str) -> Result<(), String> {
    let mut freq = 1000.0f64;
    let mut width = 1.0f64;
    let mut width_type = "q";
    let mut gain_db = 0.0f64;

    for (k, v) in parse_kv(args) {
        match k {
            Some("f" | "frequency") => {
                freq = v.parse().map_err(|_| format!("bad equalizer freq: {v}"))?;
            }
            Some("w" | "width") => {
                width = v.parse().map_err(|_| format!("bad equalizer width: {v}"))?;
            }
            Some("t" | "width_type") => width_type = v,
            Some("g" | "gain") => {
                gain_db = v.parse().map_err(|_| format!("bad equalizer gain: {v}"))?;
            }
            _ => {}
        }
    }

    let q = width_to_q(width, width_type, freq);
    let mut filt = Biquad::peaking_eq(freq, q, gain_db, sample_rate);
    filt.process_in_place(buf);
    Ok(())
}

fn apply_shelf(
    buf: &mut [f32],
    sample_rate: u32,
    args: &str,
    is_bass: bool,
) -> Result<(), String> {
    let mut freq = if is_bass { 100.0 } else { 3000.0 };
    let mut slope = 0.5f64;
    let mut gain_db = 0.0f64;

    for (k, v) in parse_kv(args) {
        match k {
            Some("f" | "frequency") => {
                freq = v.parse().map_err(|_| format!("bad shelf freq: {v}"))?;
            }
            Some("w" | "width") => {
                slope = v.parse().map_err(|_| format!("bad shelf width: {v}"))?;
            }
            Some("g" | "gain") => {
                gain_db = v.parse().map_err(|_| format!("bad shelf gain: {v}"))?;
            }
            _ => {}
        }
    }

    let mut filt = if is_bass {
        Biquad::low_shelf(freq, slope, gain_db, sample_rate)
    } else {
        Biquad::high_shelf(freq, slope, gain_db, sample_rate)
    };
    filt.process_in_place(buf);
    Ok(())
}
