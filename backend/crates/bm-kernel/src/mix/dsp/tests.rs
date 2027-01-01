use super::*;

use std::f32::consts::PI;

use ebur128::{EbuR128, Mode};

const SR: u32 = 48_000;

fn sine(freq: f32, amp: f32, len: usize, sr: u32) -> Vec<f32> {
    (0..len)
        .map(|i| amp * (2.0 * PI * freq * i as f32 / sr as f32).sin())
        .collect()
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

fn measure_lufs(samples: &[f32], sr: u32) -> f64 {
    let mut ebu = EbuR128::new(1, sr, Mode::I).expect("ebur128 init");
    ebu.add_frames_f32(samples).expect("ebur128 add");
    ebu.loudness_global().expect("ebur128 global")
}

#[test]
fn atempo_identity_faster_and_slower() {
    let src = sine(440.0, 0.5, SR as usize, SR);

    let same = apply_atempo(&src, SR, 1.0);
    assert_eq!(same, src);

    let fast = apply_atempo(&src, SR, 1.5);
    let expected_fast = (src.len() as f64 / 1.5).round() as usize;
    assert!((fast.len() as isize - expected_fast as isize).abs() <= 2);
    assert!(rms(&fast) > 0.25);

    let slow = apply_atempo(&src, SR, 0.75);
    let expected_slow = (src.len() as f64 / 0.75).round() as usize;
    assert!((slow.len() as isize - expected_slow as isize).abs() <= 2);
    assert!(rms(&slow) > 0.25);

    assert!(apply_atempo(&[], SR, 1.5).is_empty());
}

#[test]
fn sox_highpass_and_lowpass() {
    let low = sine(60.0, 0.5, SR as usize / 2, SR);
    let high = sine(6000.0, 0.5, SR as usize / 2, SR);

    let hp_low = apply_sox_chain(&low, SR, "highpass 500").unwrap();
    let hp_high = apply_sox_chain(&high, SR, "highpass 500").unwrap();
    assert!(rms(&hp_low) < rms(&low) * 0.25);
    assert!(rms(&hp_high) > rms(&high) * 0.9);

    let lp_low = apply_sox_chain(&low, SR, "lowpass 500").unwrap();
    let lp_high = apply_sox_chain(&high, SR, "lowpass 500").unwrap();
    assert!(rms(&lp_low) > rms(&low) * 0.9);
    assert!(rms(&lp_high) < rms(&high) * 0.25);
}

#[test]
fn sox_reverb_echo_gain_pad_norm_and_chain() {
    // Impulse followed by silence so reverb/echo tails are easy to inspect.
    let mut impulse = vec![0.0f32; SR as usize / 2];
    impulse[0] = 1.0;

    let rev = apply_sox_chain(&impulse, SR, "reverb 60 50 100").unwrap();
    assert_eq!(rev.len(), impulse.len());
    let tail_energy = rms(&rev[2000..16000]);
    assert!(tail_energy > 1e-4, "reverb should produce audible tail");

    let echo = apply_sox_chain(&impulse, SR, "echo 0.8 0.9 50 0.5").unwrap();
    let delay_idx = (0.050 * SR as f64).round() as usize;
    assert!((echo[0] - 0.72).abs() < 1e-4);
    assert!((echo[delay_idx] - 0.45).abs() < 1e-4);

    let sig = vec![0.25f32; 1000];
    let gained = apply_sox_chain(&sig, SR, "gain -6").unwrap();
    assert!((gained[0] - 0.25 * 10.0_f32.powf(-6.0 / 20.0)).abs() < 1e-4);

    let padded = apply_sox_chain(&sig, SR, "pad 0.1 0.2").unwrap();
    let before = (0.1 * SR as f64).round() as usize;
    let after = (0.2 * SR as f64).round() as usize;
    assert_eq!(padded.len(), before + sig.len() + after);
    assert_eq!(padded[0], 0.0);
    assert_eq!(padded[before], 0.25);
    assert_eq!(padded[padded.len() - 1], 0.0);

    let normed = apply_sox_chain(&sig, SR, "norm -3").unwrap();
    let expected_peak = 10.0_f32.powf(-3.0 / 20.0);
    assert!((normed[0] - expected_peak).abs() < 1e-4);

    // Chained multi-effect string exercising remaining allowed effects.
    let tone = sine(440.0, 0.4, 4800, SR);
    let chained = apply_sox_chain(
        &tone,
        SR,
        "highpass 80 equalizer 1000 1q 3 bass 2 treble -2 chorus flanger phaser compand 0.02,0.2 -60,-60,-20,-10,0,-3 vol 0.9 rate 48000 channels 1",
    )
    .unwrap();
    assert_eq!(chained.len(), tone.len());
    assert!(chained.iter().all(|s| s.is_finite()));
}

#[test]
fn sox_unknown_effect_returns_err() {
    let sig = vec![0.1f32; 128];
    assert!(apply_sox_chain(&sig, SR, "nonexistent 1 2").is_err());
    assert!(apply_sox_chain(&sig, SR, "highpass 80 bogus_fx").is_err());
}

#[test]
fn ffmpeg_voice_filter_chain_and_unknown_err() {
    let sig = sine(440.0, 0.5, 4800, SR);
    let same = apply_ffmpeg_voice_filter(&sig, SR, "anull").unwrap();
    assert_eq!(same, sig);

    let out = apply_ffmpeg_voice_filter(
        &sig,
        SR,
        "volume=0.8,highpass=f=80,lowpass=f=8000,aecho=0.8:0.7:12:0.15,equalizer=f=1000:t=q:w=1:g=2,bass=g=1,treble=g=-1",
    )
    .unwrap();
    assert_eq!(out.len(), sig.len());
    assert!(out.iter().all(|s| s.is_finite()));

    assert!(apply_ffmpeg_voice_filter(&sig, SR, "mystery_filter=1").is_err());
}

#[test]
fn sidechain_compress_ducks_on_loud_key_and_preserves_on_silent_key() {
    let n = SR as usize / 2;
    let base = sine(220.0, 0.5, n, SR);

    let mut untouched = base.clone();
    let silent_key = vec![0.0f32; n];
    sidechain_compress(&mut untouched, &silent_key, SR, 0.02, 6.0, 20.0, 400.0);
    assert_eq!(untouched, base);

    let mut ducked = base.clone();
    let loud_key = vec![0.8f32; n];
    sidechain_compress(&mut ducked, &loud_key, SR, 0.02, 6.0, 20.0, 400.0);
    // Inspect steady-state region after attack settles.
    let base_rms = rms(&base[n / 2..]);
    let ducked_rms = rms(&ducked[n / 2..]);
    assert!(
        ducked_rms < base_rms * 0.2,
        "expected strong ducking: base={base_rms}, ducked={ducked_rms}"
    );
}

#[test]
fn loudnorm_and_limit_hits_target_lufs_and_respects_ceiling() {
    // 1 kHz sine at ~-30 LUFS (amplitude ~0.0447 gives ~-30 LUFS on mono EBU R128).
    let mut sig = sine(1000.0, 0.0447, SR as usize * 2, SR);
    let before = measure_lufs(&sig, SR);
    assert!(
        (before - (-30.0)).abs() < 1.5,
        "setup sine should be near -30 LUFS, got {before:.2}"
    );

    let peak_db = -1.0;
    let ceiling = 10.0_f32.powf(peak_db as f32 / 20.0);
    loudnorm_and_limit(&mut sig, SR, -16.0, peak_db);

    let after = measure_lufs(&sig, SR);
    assert!(
        (after - (-16.0)).abs() < 1.0,
        "expected ~-16 LUFS after loudnorm, got {after:.2}"
    );
    let max_peak = sig.iter().fold(0.0f32, |a, &s| a.max(s.abs()));
    assert!(
        max_peak <= ceiling + 1e-5,
        "peak {max_peak} exceeded ceiling {ceiling}"
    );

    // Hot signal with transient spikes must also stay under ceiling.
    let mut hot = sine(440.0, 0.9, SR as usize, SR);
    hot[SR as usize / 2] = 5.0;
    loudnorm_and_limit(&mut hot, SR, -6.0, peak_db);
    let hot_peak = hot.iter().fold(0.0f32, |a, &s| a.max(s.abs()));
    assert!(
        hot_peak <= ceiling + 1e-5,
        "hot peak {hot_peak} exceeded ceiling {ceiling}"
    );
}

#[test]
fn crossfade_loop_fades_and_mix_into() {
    // Constant 1.0 clip looped with triangular crossfade stays 1.0 everywhere.
    let clip = vec![1.0f32; 100];
    let looped = crossfade_loop(&clip, 260, 20);
    assert_eq!(looped.len(), 260);
    for &s in &looped {
        assert!((s - 1.0).abs() < 1e-5);
    }

    // apply_fades ramps from 0 at start and down to 0 at end.
    let mut faded = vec![1.0f32; 100];
    apply_fades(&mut faded, 10, 10);
    assert_eq!(faded[0], 0.0);
    assert!((faded[5] - 0.5).abs() < 1e-5);
    assert_eq!(faded[50], 1.0);
    assert!((faded[94] - 0.5).abs() < 1e-5);
    assert_eq!(faded[99], 0.0);

    // mix_into adds at offset and truncates cleanly.
    let mut dest = vec![1.0f32; 10];
    let src = vec![0.5f32; 6];
    mix_into(&mut dest, &src, 7);
    assert_eq!(&dest[..7], &[1.0; 7]);
    assert_eq!(&dest[7..], &[1.5, 1.5, 1.5]);
}
