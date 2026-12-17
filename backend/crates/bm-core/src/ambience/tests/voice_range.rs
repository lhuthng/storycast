use super::super::track::{range_gain_db, voice_gain_db};
use super::*;
use crate::assemble::{write_wav, Wav};

/// The band is what stops one room's voice treatment from burying a speaker.
#[test]
fn the_voice_range_keeps_every_voice_between_its_bounds() {
    let range = VoiceRange::default();
    assert_eq!(range.bounds(), (-24.0, -21.0));

    // An older map with no `voice` section gets the same band.
    let missing: VoiceRange = serde_json::from_str("{}").unwrap();
    assert_eq!(missing.bounds(), (-24.0, -21.0));

    assert!(range_gain_db(-23.0, 0.2, &range).abs() < 1e-9);
    assert!((range_gain_db(-28.0, 0.2, &range) - 4.0).abs() < 1e-9);
    assert!((range_gain_db(-18.0, 0.2, &range) + 3.0).abs() < 1e-9);

    // A boost never pushes the peak ceiling.
    let capped = range_gain_db(-30.0, 0.95, &range);
    assert!(capped > 0.0 && capped < 1.0, "{capped}");
    assert!(0.95 * 10f64.powf(capped / 20.0) <= 0.98 + 1e-9);

    // Reversed bounds mean the same band.
    let reversed = VoiceRange {
        min_db: -21.0,
        max_db: -24.0,
    };
    assert_eq!(reversed.bounds(), (-24.0, -21.0));
}

#[test]
fn the_voice_range_measures_speech_and_ignores_silence() {
    let d = tmpdir("voice-range-wav");
    let p = d.join("line.wav");
    let rate = 48_000usize;
    let frames = rate * 2;
    let mut data = vec![0u8; frames * 2];
    let tone_start = rate;
    let tone_len = rate / 2;
    for i in 0..tone_len {
        let t = i as f64 / rate as f64;
        let v = ((t * 440.0 * std::f64::consts::TAU).sin() * 0.25 * i16::MAX as f64) as i16;
        let at = (tone_start + i) * 2;
        data[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    write_wav(
        &p,
        &Wav {
            channels: 1,
            sample_rate: rate as u32,
            bits: 16,
            data,
        },
    )
    .unwrap();
    let gain = voice_gain_db(&p, &VoiceRange::default()).unwrap();
    // 0.25 amplitude sine is about -15 dBFS RMS: cut to the -21 ceiling.
    assert!((gain + 6.0).abs() < 0.3, "{gain}");
    let _ = std::fs::remove_dir_all(&d);
}
