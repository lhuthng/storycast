//! SoX effect chain parser and EQ/gain/utility effects.

mod fx;

use super::biquad::Biquad;
use super::db_to_linear;

pub(super) use fx::apply_echo_taps;

const DEFAULT_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;

const ALLOWED_EFFECTS: &[&str] = &[
    "bass",
    "channels",
    "chorus",
    "compand",
    "echo",
    "equalizer",
    "flanger",
    "gain",
    "highpass",
    "lowpass",
    "norm",
    "pad",
    "phaser",
    "rate",
    "reverb",
    "treble",
    "vol",
];

fn is_effect(tok: &str) -> bool {
    ALLOWED_EFFECTS.contains(&tok)
}

/// Applies a space-separated SoX effect chain to mono `samples`.
pub(crate) fn apply_sox_chain(
    samples: &[f32],
    sample_rate: u32,
    chain: &str,
) -> Result<Vec<f32>, String> {
    let tokens: Vec<&str> = chain.split_whitespace().collect();
    if tokens.is_empty() {
        return Ok(samples.to_vec());
    }
    if sample_rate == 0 {
        return Err("sample_rate must be > 0".to_owned());
    }

    let mut buf = samples.to_vec();
    let mut idx = 0;

    while idx < tokens.len() {
        let name = tokens[idx];
        idx += 1;
        let rest = &tokens[idx..];
        let consumed = match name {
            "highpass" => apply_pass(&mut buf, sample_rate, rest, true)?,
            "lowpass" => apply_pass(&mut buf, sample_rate, rest, false)?,
            "equalizer" => apply_equalizer(&mut buf, sample_rate, rest)?,
            "bass" => apply_shelf(&mut buf, sample_rate, rest, true)?,
            "treble" => apply_shelf(&mut buf, sample_rate, rest, false)?,
            "reverb" => fx::apply_reverb(&mut buf, sample_rate, rest)?,
            "echo" => fx::apply_echo(&mut buf, sample_rate, rest)?,
            "chorus" => fx::apply_chorus(&mut buf, sample_rate, rest)?,
            "flanger" => fx::apply_flanger(&mut buf, sample_rate, rest)?,
            "phaser" => fx::apply_phaser(&mut buf, sample_rate, rest)?,
            "compand" => fx::apply_compand(&mut buf, sample_rate, rest)?,
            "gain" => apply_gain(&mut buf, rest)?,
            "vol" => apply_vol(&mut buf, rest)?,
            "norm" => apply_norm(&mut buf, rest)?,
            "pad" => apply_pad(&mut buf, sample_rate, rest)?,
            "rate" => consume_rate_args(rest),
            "channels" => consume_channels_args(rest),
            other => return Err(format!("unknown SoX effect: {other}")),
        };
        idx += consumed;
    }

    Ok(buf)
}

fn parse_freq(tok: &str) -> Option<f64> {
    if let Some(prefix) = tok.strip_suffix('k').or_else(|| tok.strip_suffix('K')) {
        prefix.parse::<f64>().ok().map(|v| v * 1000.0)
    } else {
        tok.parse::<f64>().ok()
    }
}

fn parse_width_as_q(tok: &str, freq: f64) -> Option<f64> {
    if let Some(v) = tok.strip_suffix('q').or_else(|| tok.strip_suffix('Q')) {
        return v.parse::<f64>().ok();
    }
    if let Some(v) = tok.strip_suffix('o').or_else(|| tok.strip_suffix('O')) {
        let oct = v.parse::<f64>().ok()?;
        let ratio = 2.0_f64.powf(oct);
        return Some(ratio.sqrt() / (ratio - 1.0).max(1e-6));
    }
    if let Some(v) = tok.strip_suffix('h').or_else(|| tok.strip_suffix('H')) {
        let hz = v.parse::<f64>().ok()?;
        return Some((freq / hz.max(1.0)).max(0.05));
    }
    if let Some(v) = tok.strip_suffix('k').or_else(|| tok.strip_suffix('K')) {
        let khz = v.parse::<f64>().ok()?;
        return Some((freq / (khz * 1000.0).max(1.0)).max(0.05));
    }
    tok.parse::<f64>().ok()
}

fn apply_pass(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
    is_highpass: bool,
) -> Result<usize, String> {
    let mut i = 0;
    if args.get(i).is_some_and(|&t| t == "-1" || t == "-2") {
        i += 1;
    }
    let freq = args
        .get(i)
        .and_then(|t| parse_freq(t))
        .ok_or_else(|| "highpass/lowpass requires a frequency".to_owned())?;
    i += 1;

    let mut q = DEFAULT_Q;
    if let Some(&tok) = args.get(i) {
        if !is_effect(tok) {
            if let Some(parsed_q) = parse_width_as_q(tok, freq) {
                q = parsed_q;
                i += 1;
            }
        }
    }

    let mut filt = if is_highpass {
        Biquad::highpass(freq, q, sample_rate)
    } else {
        Biquad::lowpass(freq, q, sample_rate)
    };
    filt.process_in_place(buf);
    Ok(i)
}

fn apply_equalizer(buf: &mut [f32], sample_rate: u32, args: &[&str]) -> Result<usize, String> {
    if args.len() < 3 {
        return Err("equalizer requires <freq> <width> <gain_db>".to_owned());
    }
    let freq = parse_freq(args[0]).ok_or_else(|| format!("bad equalizer freq: {}", args[0]))?;
    let q = parse_width_as_q(args[1], freq)
        .ok_or_else(|| format!("bad equalizer width: {}", args[1]))?;
    let gain_db: f64 = args[2]
        .parse()
        .map_err(|_| format!("bad equalizer gain: {}", args[2]))?;

    let mut filt = Biquad::peaking_eq(freq, q, gain_db, sample_rate);
    filt.process_in_place(buf);
    Ok(3)
}

fn apply_shelf(
    buf: &mut [f32],
    sample_rate: u32,
    args: &[&str],
    is_bass: bool,
) -> Result<usize, String> {
    let gain_db: f64 = args
        .first()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| "bass/treble requires <gain_db>".to_owned())?;
    let mut i = 1;
    let mut freq = if is_bass { 100.0 } else { 3000.0 };
    let mut slope = 0.5;

    if let Some(&tok) = args.get(i) {
        if !is_effect(tok) {
            if let Some(f) = parse_freq(tok) {
                freq = f;
                i += 1;
                if let Some(&s_tok) = args.get(i) {
                    if !is_effect(s_tok) {
                        if let Ok(s) = s_tok.strip_suffix('s').unwrap_or(s_tok).parse::<f64>() {
                            slope = s;
                            i += 1;
                        }
                    }
                }
            }
        }
    }

    let mut filt = if is_bass {
        Biquad::low_shelf(freq, slope, gain_db, sample_rate)
    } else {
        Biquad::high_shelf(freq, slope, gain_db, sample_rate)
    };
    filt.process_in_place(buf);
    Ok(i)
}

fn normalize_peak(buf: &mut [f32], target_db: f64) {
    let peak = buf.iter().fold(0.0f32, |acc, &s| acc.max(s.abs()));
    if peak > 1e-9 {
        let target = db_to_linear(target_db) as f32;
        let scale = target / peak;
        for s in buf.iter_mut() {
            *s *= scale;
        }
    }
}

fn apply_gain(buf: &mut [f32], args: &[&str]) -> Result<usize, String> {
    let mut i = 0;
    let mut normalize = false;
    while let Some(&tok) = args.get(i) {
        if matches!(tok, "-e" | "-b" | "-B" | "-r" | "-n" | "-l" | "-h") {
            if tok == "-n" {
                normalize = true;
            }
            i += 1;
        } else {
            break;
        }
    }

    let mut db = 0.0f64;
    if let Some(&tok) = args.get(i) {
        if !is_effect(tok) {
            if let Ok(v) = tok.parse::<f64>() {
                db = v;
                i += 1;
            }
        }
    }

    if normalize {
        normalize_peak(buf, db);
    } else if db.abs() > 1e-9 {
        let scale = db_to_linear(db) as f32;
        for s in buf.iter_mut() {
            *s *= scale;
        }
    }
    Ok(i)
}

fn apply_vol(buf: &mut [f32], args: &[&str]) -> Result<usize, String> {
    let val: f64 = args
        .first()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| "vol requires <gain>".to_owned())?;
    let mut i = 1;
    let mut kind = "amplitude";
    if let Some(&tok) = args.get(i) {
        if matches!(tok, "amplitude" | "power" | "dB" | "db") {
            kind = tok;
            i += 1;
            if let Some(&lim) = args.get(i) {
                if !is_effect(lim) && lim.parse::<f64>().is_ok() {
                    i += 1;
                }
            }
        }
    }

    let scale = match kind {
        "power" => (val.abs().sqrt() * val.signum()) as f32,
        "dB" | "db" => db_to_linear(val) as f32,
        _ => val as f32,
    };
    for s in buf.iter_mut() {
        *s *= scale;
    }
    Ok(i)
}

fn apply_norm(buf: &mut [f32], args: &[&str]) -> Result<usize, String> {
    let mut i = 0;
    let mut db = 0.0f64;
    if let Some(&tok) = args.get(i) {
        if !is_effect(tok) {
            if let Ok(v) = tok.parse::<f64>() {
                db = v;
                i += 1;
            }
        }
    }
    normalize_peak(buf, db);
    Ok(i)
}

fn apply_pad(buf: &mut Vec<f32>, sample_rate: u32, args: &[&str]) -> Result<usize, String> {
    let before_s: f64 = args
        .first()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| "pad requires <before_s> [after_s]".to_owned())?;
    let mut i = 1;
    let mut after_s = 0.0f64;
    if let Some(&tok) = args.get(i) {
        if !is_effect(tok) {
            if let Ok(v) = tok.parse::<f64>() {
                after_s = v;
                i += 1;
            }
        }
    }

    let before = (before_s.max(0.0) * sample_rate as f64).round() as usize;
    let after = (after_s.max(0.0) * sample_rate as f64).round() as usize;
    if before > 0 || after > 0 {
        let mut padded = Vec::with_capacity(before + buf.len() + after);
        padded.resize(before, 0.0);
        padded.extend_from_slice(buf);
        padded.resize(padded.len() + after, 0.0);
        *buf = padded;
    }
    Ok(i)
}

fn consume_rate_args(args: &[&str]) -> usize {
    let mut i = 0;
    while let Some(&tok) = args.get(i) {
        if is_effect(tok) {
            break;
        }
        if tok.starts_with('-') || parse_freq(tok).is_some() {
            i += 1;
        } else {
            break;
        }
    }
    i
}

fn consume_channels_args(args: &[&str]) -> usize {
    if args.first().is_some_and(|t| t.parse::<usize>().is_ok()) {
        1
    } else {
        0
    }
}
