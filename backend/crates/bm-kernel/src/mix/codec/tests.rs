use super::*;

use std::f32::consts::TAU;
use tempfile::tempdir;

fn sine_wave(freq_hz: f32, sample_rate: u32, duration_secs: f32) -> Vec<f32> {
    let n = (sample_rate as f32 * duration_secs).round() as usize;
    (0..n)
        .map(|i| 0.5 * (TAU * freq_hz * i as f32 / sample_rate as f32).sin())
        .collect()
}

fn estimate_freq_zero_crossings(samples: &[f32], sample_rate: u32) -> f32 {
    // Trim 10% from each end to avoid edge transients.
    let trim = samples.len() / 10;
    let slice = &samples[trim..samples.len().saturating_sub(trim)];
    let crossings = slice
        .windows(2)
        .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
        .count();
    crossings as f32 * sample_rate as f32 / slice.len() as f32
}

#[test]
fn wav_round_trip_mono_and_stereo_and_bytes() {
    let dir = tempdir().unwrap();
    let samples = sine_wave(440.0, 24_000, 0.5);

    for channels in [1u8, 2u8] {
        let path = dir.path().join(format!("tone_{channels}ch.wav"));
        write_wav_s16(&path, &samples, 24_000, channels).unwrap();

        let decoded = decode_file(&path).unwrap();
        assert_eq!(decoded.sample_rate, 24_000);
        assert_eq!(decoded.samples.len(), samples.len());

        let max_err = decoded
            .samples
            .iter()
            .zip(&samples)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 1e-3, "max error {max_err} too large");

        let dur = probe_duration(&path).unwrap();
        assert!((dur - 0.5).abs() < 1e-3, "unexpected duration {dur}");

        let raw = std::fs::read(&path).unwrap();
        let from_bytes = decode_bytes(&raw, Some("wav")).unwrap();
        assert_eq!(from_bytes.sample_rate, 24_000);
        assert_eq!(from_bytes.samples.len(), samples.len());
    }
}

#[test]
fn resample_up_and_down_preserves_duration_and_frequency() {
    let src_24k = sine_wave(440.0, 24_000, 0.5);
    let up_48k = resample_mono(&src_24k, 24_000, 48_000).unwrap();
    assert_eq!(up_48k.len(), 24_000);
    let f_up = estimate_freq_zero_crossings(&up_48k, 48_000);
    assert!((f_up - 440.0).abs() < 5.0, "upsampled freq {f_up}");

    let down_24k = resample_mono(&up_48k, 48_000, 24_000).unwrap();
    assert_eq!(down_24k.len(), 12_000);
    let f_down = estimate_freq_zero_crossings(&down_24k, 24_000);
    assert!((f_down - 440.0).abs() < 5.0, "downsampled freq {f_down}");

    // Short 50ms clip preserves expected length and non-zero energy.
    let short = sine_wave(440.0, 24_000, 0.05);
    let short_48k = resample_mono(&short, 24_000, 48_000).unwrap();
    assert_eq!(short_48k.len(), 2_400);
    let peak = short_48k.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(peak > 0.3, "short clip lost energy: peak={peak}");
}

#[test]
fn resample_noop_and_empty() {
    let samples = vec![0.1, -0.2, 0.3];
    assert_eq!(resample_mono(&samples, 48_000, 48_000).unwrap(), samples);
    assert!(resample_mono(&[], 24_000, 48_000).unwrap().is_empty());
}

#[test]
fn encode_output_round_trip_wav_flac_mp3() {
    let dir = tempdir().unwrap();
    let samples = sine_wave(440.0, 24_000, 1.0);

    let cases = [
        (
            "out.wav",
            MixOutputConfig {
                format: MixOutputFormat::Wav,
                quality: MixOutputQuality::Balanced,
                bitrate: "48k".to_owned(),
                sample_rate: 48_000,
                channels: 1,
            },
            0.02,
            true,
        ),
        (
            "out.flac",
            MixOutputConfig {
                format: MixOutputFormat::Flac,
                quality: MixOutputQuality::Best,
                bitrate: "48k".to_owned(),
                sample_rate: 48_000,
                channels: 2,
            },
            0.02,
            true,
        ),
        (
            "out.mp3",
            MixOutputConfig {
                format: MixOutputFormat::Mp3,
                quality: MixOutputQuality::Fast,
                bitrate: "128k".to_owned(),
                sample_rate: 48_000,
                channels: 1,
            },
            0.08,
            true,
        ),
        (
            "out_default.mp3",
            MixOutputConfig::default(),
            0.08,
            false,
        ),
        (
            "out_stereo.mp3",
            MixOutputConfig {
                format: MixOutputFormat::Mp3,
                quality: MixOutputQuality::Best,
                bitrate: "192k".to_owned(),
                sample_rate: 44_100,
                channels: 2,
            },
            0.08,
            true,
        ),
    ];

    for (name, cfg, tol, expect_exact_rate) in cases {
        let path = dir.path().join(name);
        encode_output(&path, &samples, 24_000, &cfg).unwrap();

        let decoded = decode_file(&path).unwrap_or_else(|e| {
            panic!(
                "decode failed for {name} (len={}): {e}",
                std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
            )
        });
        if expect_exact_rate {
            assert_eq!(decoded.sample_rate, cfg.sample_rate, "rate for {name}");
        }

        let dur = probe_duration(&path).unwrap();
        assert!(
            (dur - 1.0).abs() < tol,
            "duration {dur} outside tolerance {tol} for {name}"
        );

        let freq = estimate_freq_zero_crossings(&decoded.samples, decoded.sample_rate);
        assert!(
            (freq - 440.0).abs() < 10.0,
            "decoded freq {freq} for {name}"
        );
    }
}

#[test]
fn parse_mp3_bitrate_variants() {
    assert_eq!(parse_mp3_bitrate("48k").unwrap() as u16, 48);
    assert_eq!(parse_mp3_bitrate("128K").unwrap() as u16, 128);
    assert_eq!(parse_mp3_bitrate("192kbps").unwrap() as u16, 192);
    assert_eq!(parse_mp3_bitrate("64000").unwrap() as u16, 64);
    assert!(parse_mp3_bitrate("bogus").is_err());
}

#[test]
fn encode_output_m4a_and_ogg_need_ffmpeg() {
    let dir = tempdir().unwrap();
    let samples = sine_wave(440.0, 24_000, 0.1);

    for format in [MixOutputFormat::M4a, MixOutputFormat::Ogg] {
        let cfg = MixOutputConfig {
            format,
            quality: MixOutputQuality::Balanced,
            bitrate: "128k".to_owned(),
            sample_rate: 48_000,
            channels: 1,
        };
        let path = dir.path().join(format!("out.{}", format.ext()));
        let err = encode_output(&path, &samples, 24_000, &cfg).unwrap_err();
        assert_eq!(err, "format_needs_ffmpeg");
    }
}

#[test]
fn encode_segment_bytes_round_trip_flac_and_mp3() {
    let dir = tempdir().unwrap();
    let wav_path = dir.path().join("seg.wav");
    let samples = sine_wave(440.0, 24_000, 0.5);
    write_wav_s16(&wav_path, &samples, 24_000, 1).unwrap();
    let raw = std::fs::read(&wav_path).unwrap();

    // Default WAV config is a zero-cost passthrough.
    let same = encode_segment_bytes(&raw, Some("wav"), &SegmentAudioConfig::default()).unwrap();
    assert_eq!(same, raw);

    // FLAC lossless segment compression.
    let flac_cfg = SegmentAudioConfig {
        format: SegmentAudioFormat::Flac,
        quality: MixOutputQuality::Balanced,
        bitrate: "96k".to_owned(),
        sample_rate: None,
    };
    let flac = encode_segment_bytes(&raw, Some("wav"), &flac_cfg).unwrap();
    let flac_buf = decode_bytes(&flac, Some("flac")).unwrap();
    assert_eq!(flac_buf.sample_rate, 24_000);
    assert!(flac.len() < raw.len());

    // MP3 segment compression with resample.
    let mp3_cfg = SegmentAudioConfig {
        format: SegmentAudioFormat::Mp3,
        quality: MixOutputQuality::Fast,
        bitrate: "96k".to_owned(),
        sample_rate: Some(48_000),
    };
    let mp3 = encode_segment_bytes(&raw, Some("wav"), &mp3_cfg).unwrap();
    let mp3_buf = decode_bytes(&mp3, Some("mp3")).unwrap();
    assert_eq!(mp3_buf.sample_rate, 48_000);
}

#[test]
#[ignore]
fn bench_compare_vs_ffmpeg_sox() {
    use std::process::Command;
    use std::time::Instant;

    let dir = tempdir().unwrap();
    // Use real narrator voice blob from origins if present; fallback to synthetic 10s speech-like signal.
    let real_voice = std::path::Path::new(
        "/Volumes/SSD/GitHub/storycast/origins/voices/narrator/clips/b4b4eaa9590af57872768ab19e1ad01c023c8bf4d0123399a2b1f4b72046cadc",
    );
    let (voice_buf, label) = if real_voice.is_file() {
        (decode_file(real_voice).unwrap(), "real narrator voice clip")
    } else {
        (
            AudioBuf {
                samples: sine_wave(220.0, 24_000, 10.0),
                sample_rate: 24_000,
            },
            "synthetic 10s",
        )
    };
    let src_wav = dir.path().join("src.wav");
    write_wav_s16(&src_wav, &voice_buf.samples, voice_buf.sample_rate, 1).unwrap();
    let src_bytes = std::fs::read(&src_wav).unwrap();
    let src_dur = voice_buf.samples.len() as f64 / f64::from(voice_buf.sample_rate);
    println!(
        "\n=== INPUT: {label} ({:.2}s, {} Hz, {} bytes WAV) ===",
        src_dur,
        voice_buf.sample_rate,
        src_bytes.len()
    );

    // 1. Decode + Resample to 48kHz
    let t0 = Instant::now();
    let dec = decode_file(&src_wav).unwrap();
    let pcm48 = resample_mono(&dec.samples, dec.sample_rate, 48_000).unwrap();
    let rust_res_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let ff_res_wav = dir.path().join("ff_48k.wav");
    let t0 = Instant::now();
    let st = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-i"])
        .arg(&src_wav)
        .args(["-ar", "48000", "-ac", "1"])
        .arg(&ff_res_wav)
        .status()
        .unwrap();
    assert!(st.success());
    let ff_res_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let ff_pcm48 = decode_file(&ff_res_wav).unwrap().samples;
    println!(
        "[resample ->48k] rust={rust_res_ms:.1}ms ({} smp) | ffmpeg={ff_res_ms:.1}ms ({} smp)",
        pcm48.len(),
        ff_pcm48.len()
    );

    // Helper: measure LUFS + peak dBFS
    let measure = |s: &[f32], sr: u32| -> (f64, f64) {
        let mut ebu = ebur128::EbuR128::new(1, sr, ebur128::Mode::I).unwrap();
        ebu.add_frames_f32(s).unwrap();
        let lufs = ebu.loudness_global().unwrap_or(f64::NEG_INFINITY);
        let peak = s.iter().fold(0.0f32, |m, &v| m.max(v.abs())).max(1e-9);
        (lufs, 20.0 * f64::from(peak).log10())
    };

    // 2. Segment encoding size & speed
    println!("\n--- Segment encoding (speak.audio) ---");
    for (name, fmt, q, br) in [
        ("wav", SegmentAudioFormat::Wav, MixOutputQuality::Balanced, "96k"),
        ("flac-fast", SegmentAudioFormat::Flac, MixOutputQuality::Fast, "96k"),
        ("flac-balanced", SegmentAudioFormat::Flac, MixOutputQuality::Balanced, "96k"),
        ("flac-best", SegmentAudioFormat::Flac, MixOutputQuality::Best, "96k"),
        ("mp3-96k-fast", SegmentAudioFormat::Mp3, MixOutputQuality::Fast, "96k"),
        ("mp3-96k-balanced", SegmentAudioFormat::Mp3, MixOutputQuality::Balanced, "96k"),
        ("mp3-96k-best", SegmentAudioFormat::Mp3, MixOutputQuality::Best, "96k"),
    ] {
        let cfg = SegmentAudioConfig {
            format: fmt,
            quality: q,
            bitrate: br.to_owned(),
            sample_rate: None,
        };
        let t0 = Instant::now();
        let out = encode_segment_bytes(&src_bytes, Some("wav"), &cfg).unwrap();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ratio = (out.len() as f64 / src_bytes.len() as f64) * 100.0;
        println!("  {name:<18} {ms:6.1}ms | {:>8} B ({ratio:5.1}% of WAV)", out.len());
    }

    // 3. Chapter output encoding: Rust vs FFmpeg
    println!("\n--- Output encoding: Rust vs FFmpeg (48kHz mono) ---");
    for (name, fmt, q, br, ff_codec) in [
        ("mp3-48k-fast", MixOutputFormat::Mp3, MixOutputQuality::Fast, "48k", "libmp3lame"),
        ("mp3-48k-balanced", MixOutputFormat::Mp3, MixOutputQuality::Balanced, "48k", "libmp3lame"),
        ("mp3-48k-best", MixOutputFormat::Mp3, MixOutputQuality::Best, "48k", "libmp3lame"),
        ("mp3-128k-balanced", MixOutputFormat::Mp3, MixOutputQuality::Balanced, "128k", "libmp3lame"),
        ("flac-balanced", MixOutputFormat::Flac, MixOutputQuality::Balanced, "48k", "flac"),
        ("wav", MixOutputFormat::Wav, MixOutputQuality::Balanced, "48k", "pcm_s16le"),
    ] {
        let cfg = MixOutputConfig {
            format: fmt,
            quality: q,
            bitrate: br.to_owned(),
            sample_rate: 48_000,
            channels: 1,
        };
        let r_out = dir.path().join(format!("r_{name}.{}", fmt.ext()));
        let t0 = Instant::now();
        encode_output(&r_out, &pcm48, 48_000, &cfg).unwrap();
        let r_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let r_sz = std::fs::metadata(&r_out).unwrap().len();
        let r_dec = decode_file(&r_out).unwrap();
        let (r_lufs, r_pk) = measure(&r_dec.samples, r_dec.sample_rate);

        let f_out = dir.path().join(format!("f_{name}.{}", fmt.ext()));
        let t0 = Instant::now();
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-y", "-v", "error", "-i"])
            .arg(&ff_res_wav)
            .args(["-c:a", ff_codec]);
        if fmt.uses_bitrate() {
            cmd.args(["-b:a", br]);
        }
        assert!(cmd.arg(&f_out).status().unwrap().success());
        let f_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let f_sz = std::fs::metadata(&f_out).unwrap().len();
        let f_dec = decode_file(&f_out).unwrap();
        let (f_lufs, f_pk) = measure(&f_dec.samples, f_dec.sample_rate);

        println!(
            "  {name:<18} | rust: {r_ms:5.1}ms {:>7}B {r_lufs:6.2}LUFS {r_pk:5.2}dB | ffmpeg: {f_ms:5.1}ms {:>7}B {f_lufs:6.2}LUFS {f_pk:5.2}dB",
            r_sz, f_sz
        );
    }

    // 4. DSP functions: Rust vs SoX / FFmpeg
    println!("\n--- DSP functions: Rust vs SoX / FFmpeg ---");
    let dsp_cases: &[(&str, &str, &[&str])] = &[
        ("highpass 120", "highpass 120", &["highpass", "120"]),
        ("lowpass 4000", "lowpass 4000", &["lowpass", "4000"]),
        ("equalizer", "equalizer 1000 1.0 3", &["equalizer", "1000", "1.0", "3"]),
        ("bass 4", "bass 4", &["bass", "4"]),
        ("treble -3", "treble -3", &["treble", "-3"]),
        ("reverb", "reverb", &["reverb"]),
        ("echo", "echo 0.8 0.88 60 0.4", &["echo", "0.8", "0.88", "60", "0.4"]),
        ("chorus", "chorus 0.7 0.9 55 0.4 0.25 2 -t", &["chorus", "0.7", "0.9", "55", "0.4", "0.25", "2", "-t"]),
        ("flanger", "flanger", &["flanger"]),
        ("phaser", "phaser 0.8 0.74 3 0.4 0.5 -t", &["phaser", "0.8", "0.74", "3", "0.4", "0.5", "-t"]),
        ("compand", "compand 0.3,1 6:-70,-60,-20 -5 -90 0.2", &["compand", "0.3,1", "6:-70,-60,-20", "-5", "-90", "0.2"]),
        ("gain -3", "gain -3", &["gain", "-3"]),
        ("vol 0.5", "vol 0.5", &["vol", "0.5"]),
        ("norm -1", "norm -1", &["norm", "-1"]),
        ("pad 0.5 0.5", "pad 0.5 0.5", &["pad", "0.5", "0.5"]),
        ("rate 24000", "rate 24000", &["rate", "24000"]),
        ("channels 1", "channels 1", &["channels", "1"]),
        (
            "chain: hp+eq+rev",
            "highpass 120 equalizer 2000 1.0 2 reverb 50 50 60",
            &["highpass", "120", "equalizer", "2000", "1.0", "2", "reverb", "50", "50", "60"],
        ),
    ];
    for &(label, chain, sox_args) in dsp_cases {
        let t0 = Instant::now();
        let r_fx = crate::mix::dsp::apply_sox_chain(&pcm48, 48_000, chain).unwrap();
        let r_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let (r_lufs, r_pk) = measure(&r_fx, 48_000);

        let s_out = dir.path().join(format!("sox_{}.wav", label.replace(' ', "_")));
        let t0 = Instant::now();
        let st = Command::new("sox")
            .arg(&ff_res_wav)
            .arg(&s_out)
            .args(sox_args)
            .status()
            .unwrap();
        assert!(st.success());
        let s_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let s_dec = decode_file(&s_out).unwrap();
        let (s_lufs, s_pk) = measure(&s_dec.samples, s_dec.sample_rate);
        println!(
            "  {label:<18} | rust: {r_ms:5.1}ms {r_lufs:6.2}LUFS {r_pk:5.2}dB | sox: {s_ms:5.1}ms {s_lufs:6.2}LUFS {s_pk:5.2}dB"
        );
    }

    // atempo 1.25
    let t0 = Instant::now();
    let r_tempo = crate::mix::dsp::apply_atempo(&pcm48, 48_000, 1.25);
    let r_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let f_tempo_out = dir.path().join("ff_atempo.wav");
    let t0 = Instant::now();
    assert!(Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-i"])
        .arg(&ff_res_wav)
        .args(["-af", "atempo=1.25"])
        .arg(&f_tempo_out)
        .status()
        .unwrap()
        .success());
    let f_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let f_tempo = decode_file(&f_tempo_out).unwrap().samples;
    println!(
        "  {:<18} | rust: {r_ms:5.1}ms ({:.3}s) | ffmpeg: {f_ms:5.1}ms ({:.3}s)",
        "atempo 1.25",
        r_tempo.len() as f64 / 48_000.0,
        f_tempo.len() as f64 / 48_000.0
    );

    // loudnorm (-16 LUFS, -1.5 dBTP)
    let mut r_norm = pcm48.clone();
    let t0 = Instant::now();
    crate::mix::dsp::loudnorm_and_limit(&mut r_norm, 48_000, -16.0, -1.5);
    let r_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let (r_lufs, r_pk) = measure(&r_norm, 48_000);

    let f_norm_out = dir.path().join("ff_loudnorm.wav");
    let t0 = Instant::now();
    assert!(Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-i"])
        .arg(&ff_res_wav)
        .args(["-af", "loudnorm=I=-16:TP=-1.5:LRA=11,alimiter=limit=0.841395:attack=5:release=100:level=0"])
        .arg(&f_norm_out)
        .status()
        .unwrap()
        .success());
    let f_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let f_norm = decode_file(&f_norm_out).unwrap().samples;
    let (f_lufs, f_pk) = measure(&f_norm, 48_000);
    println!(
        "  {:<18} | rust: {r_ms:5.1}ms {r_lufs:6.2}LUFS {r_pk:5.2}dB | ffmpeg: {f_ms:5.1}ms {f_lufs:6.2}LUFS {f_pk:5.2}dB",
        "loudnorm+limit"
    );
}
