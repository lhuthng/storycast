use super::*;

fn sample_score() -> Score {
    Score {
        meta: ScoreMeta {
            book_id: "book-1".into(),
            chapter_id: "ch-1".into(),
            sample_rate: 48_000,
            title_take: Some(0),
            global_speed: 1.0,
            line_gap_ms: 300,
            max_beats: 2,
            ..ScoreMeta::default()
        },
        pool: vec![
            PoolAsset {
                asset_ref: "hash-title".into(),
                kind: PoolKind::Speech {
                    take_id: "ch-1#title".into(),
                    marks: vec![],
                },
                duration_ms: 1500,
                sample_rate: 48_000,
                channels: 1,
            },
            PoolAsset {
                asset_ref: "hash-line1".into(),
                kind: PoolKind::Speech {
                    take_id: "ch-1#s1".into(),
                    marks: vec![(1, 800)],
                },
                duration_ms: 2000,
                sample_rate: 48_000,
                channels: 1,
            },
            PoolAsset {
                asset_ref: "hash-hit".into(),
                kind: PoolKind::Sound {
                    track: TrackKind::Hit,
                    looped: false,
                    level_cb: -300,
                    hold_ms: None,
                },
                duration_ms: 1200,
                sample_rate: 48_000,
                channels: 1,
            },
            PoolAsset {
                asset_ref: "hash-music-a".into(),
                kind: PoolKind::Sound {
                    track: TrackKind::Music,
                    looped: true,
                    level_cb: -1200,
                    hold_ms: None,
                },
                duration_ms: 10_000,
                sample_rate: 48_000,
                channels: 1,
            },
            PoolAsset {
                asset_ref: "hash-music-b".into(),
                kind: PoolKind::Sound {
                    track: TrackKind::Music,
                    looped: true,
                    level_cb: -1200,
                    hold_ms: None,
                },
                duration_ms: 10_000,
                sample_rate: 48_000,
                channels: 1,
            },
        ],
        cast: vec![CastSpeaker {
            entity_id: "narrator".into(),
            name: "Narrator".into(),
            voice: "emelita".into(),
        }],
        fx_table: vec![FxChain {
            engine: FxEngine::Sox,
            raw: "highpass 80".into(),
        }],
        lines: vec![
            ScoreLine {
                id: 0,
                speaker: 0,
                asset: 0,
                duration_ms: 1500,
                tail_ms: 0,
                gap_ms: None,
                fade_in_ms: 10,
                fade_out_ms: 10,
                fx_sox: None,
                fx_ffmpeg: None,
                gain_cb: 0,
            },
            ScoreLine {
                id: 1,
                speaker: 0,
                asset: 1,
                duration_ms: 2000,
                tail_ms: 50,
                gap_ms: None,
                fade_in_ms: 10,
                fade_out_ms: 10,
                fx_sox: Some(0),
                fx_ffmpeg: None,
                gain_cb: 0,
            },
        ],
        accompaniment: vec![
            AccompCue {
                track: TrackKind::Hit,
                asset: 2,
                cue_index: 1,
                start_anchor: ScoreAnchor::LineMark {
                    line_id: 1,
                    cue_index: 1,
                    offset_ms: 0,
                },
                end_anchor: None,
                hold_ms: None,
                looped: false,
                loop_xfade_ms: 0,
                base_gain_cb: -300,
                fade_in_ms: None,
                fade_out_ms: None,
                tail_gain_cb: 0,
                pause_gain_cb: 0,
                ramp_ms: 0,
                oneshot_out_ms: 0,
                beat_pause_ms: 0,
            },
            AccompCue {
                track: TrackKind::Music,
                asset: 3,
                cue_index: 2,
                start_anchor: ScoreAnchor::ChapterStart { offset_ms: 0 },
                end_anchor: None,
                hold_ms: None,
                looped: true,
                loop_xfade_ms: 1000,
                base_gain_cb: -1200,
                fade_in_ms: None,
                fade_out_ms: None,
                tail_gain_cb: 0,
                pause_gain_cb: 0,
                ramp_ms: 200,
                oneshot_out_ms: 0,
                beat_pause_ms: 0,
            },
            AccompCue {
                track: TrackKind::Music,
                asset: 4,
                cue_index: 3,
                start_anchor: ScoreAnchor::LineEdge {
                    line_id: 1,
                    edge: AnchorEdge::Start,
                    offset_ms: 0,
                },
                end_anchor: None,
                hold_ms: None,
                looped: true,
                loop_xfade_ms: 1000,
                base_gain_cb: -1200,
                fade_in_ms: None,
                fade_out_ms: None,
                tail_gain_cb: 0,
                pause_gain_cb: 0,
                ramp_ms: 200,
                oneshot_out_ms: 0,
                beat_pause_ms: 0,
            },
        ],
        duck: DuckParams::default(),
        text: vec![
            LineText {
                line_id: 0,
                text: "Chapter One".into(),
            },
            LineText {
                line_id: 1,
                text: "The door slammed shut.".into(),
            },
        ],
    }
}

#[test]
fn score_binary_roundtrip_and_unknown_chunk_skip() {
    let score = sample_score();
    let mut bytes = score.encode().expect("encode");
    // Append an unknown future chunk ("VDEO") — decoder must skip it cleanly.
    bytes.extend_from_slice(b"VDEO");
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&[1, 2, 3, 4]);

    let decoded = Score::decode(&bytes).expect("decode");
    assert_eq!(decoded, score);
}

#[test]
fn resolve_marks_title_end_adjacent_music_xfade_and_controls() {
    let score = sample_score();
    let tl = score.resolve(&PlaybackControls::default());

    assert_eq!(tl.title_end_s, Some(1.5));
    // Line 1 starts after title (1.5s) + line_gap (0.3s) = 1.8s.
    assert!((tl.speech[1].start_s - 1.8).abs() < 1e-6);
    // Hit cue anchored at mark 800ms inside line 1 -> 1.8 + 0.8 = 2.6s.
    assert!((tl.cues[0].start_s - 2.6).abs() < 1e-6);
    // Music A extends into Music B by music_xfade_ms (2.5s).
    let xfade = score.meta.fades.music_xfade_ms as f64 / 1000.0;
    assert!((tl.cues[1].play_end_s - (tl.cues[2].start_s + xfade)).abs() < 1e-6);
    assert!((tl.cues[2].fade_in_s - xfade).abs() < 1e-6);

    // Live pause_scale shifts line 1 and keeps mid-line mark locked to it.
    let fast = score.resolve(&PlaybackControls {
        pause_scale: 2.0,
        sfx_enabled: false,
        ..PlaybackControls::default()
    });
    assert!((fast.speech[1].start_s - 2.1).abs() < 1e-6);
    assert!((fast.cues[0].start_s - 2.9).abs() < 1e-6);
    assert_eq!(fast.cues[0].base_gain, 0.0);

    // WebVTT & SRT export.
    let vtt = tl.to_webvtt();
    assert!(vtt.starts_with("WEBVTT\n\n"));
    assert!(vtt.contains("00:00:01.800 --> 00:00:03.800\nThe door slammed shut."));
    let srt = tl.to_srt();
    assert!(srt.contains("00:00:01,800 --> 00:00:03,800\nThe door slammed shut."));
}

fn sine_wave(sr: u32, secs: f64, freq: f64, amp: f32) -> Vec<f32> {
    let n = (sr as f64 * secs).round() as usize;
    (0..n)
        .map(|i| amp * (2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64).sin() as f32)
        .collect()
}

#[test]
fn streamer_offline_seek_and_wav_export_work_consistently() {
    use std::collections::HashMap;

    let sr = 48_000;
    let score = sample_score();
    let mut pcm: HashMap<u16, Vec<f32>> = HashMap::new();
    pcm.insert(0, sine_wave(sr, 1.5, 220.0, 0.35));
    pcm.insert(1, sine_wave(sr, 2.0, 330.0, 0.35));
    pcm.insert(2, sine_wave(sr, 1.2, 880.0, 0.25));
    pcm.insert(3, sine_wave(sr, 2.0, 110.0, 0.20));
    pcm.insert(4, sine_wave(sr, 2.0, 165.0, 0.20));

    // Offline render produces non-silent normalized audio and valid WAV bytes.
    let offline = render_offline(&score, &PlaybackControls::default(), &pcm).expect("offline");
    assert!(!offline.is_empty());
    let rms_off = (offline.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / offline.len() as f64)
        .sqrt();
    assert!(rms_off > 0.05 && rms_off < 0.8, "unexpected offline rms {rms_off}");
    let wav = encode_wav_s16_bytes(&offline[..480], sr);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(wav.len(), 44 + 480 * 2);

    // Sequential 128-frame streamer covers exact total_samples and matches seek().
    let mut streamer = ScoreStreamer::new(score.clone(), PlaybackControls::default());
    let mut streamed = Vec::with_capacity(streamer.total_samples());
    let mut block = [0.0_f32; 128];
    while !streamer.is_finished() {
        let n = streamer.process_block(&mut block, &pcm);
        assert!(n > 0);
        streamed.extend_from_slice(&block[..n]);
    }
    assert_eq!(streamed.len(), offline.len());

    // Seek to 2000ms and compare against sequential stream at 2000ms (should match closely).
    streamer.seek(2000, &pcm);
    let mut after_seek = [0.0_f32; 256];
    let n = streamer.process_block(&mut after_seek, &pcm);
    assert_eq!(n, 256);
    let at_2s = (sr as usize) * 2;
    let max_diff = after_seek
        .iter()
        .zip(&streamed[at_2s..at_2s + 256])
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f32, f32::max);
    assert!(max_diff < 1e-3, "seek pre-roll mismatch: {max_diff}");
}

#[test]
fn lazy_crossfade_loop_matches_eager_crossfade_loop() {
    let clip = sine_wave(48_000, 0.05, 440.0, 0.5);
    let target = clip.len() * 3 + 123;
    let xfade = 200;
    let eager = dsp::crossfade_loop(&clip, target, xfade);
    for (i, &expected) in eager.iter().enumerate() {
        let got = sample_crossfade_loop(&clip, i, xfade);
        assert!((got - expected).abs() < 1e-5, "mismatch at {i}: {got} vs {expected}");
    }
}
