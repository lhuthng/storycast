use super::codec;
use super::dsp;
use super::plan::{CueSlice, MixPlan, SpeechSlice};
use super::*;

use crate::chain::Chain;
use crate::contracts::{CueKind, ScoreSheet};
use crate::keys::Hash32;

const MIX_RATE: u32 = 48_000;

pub(crate) struct MixOutput {
    pub audio: Option<ChapterAudio>,
    pub sheet: CueSheet,
    pub score: ScoreSheet,
}

fn bounce_enabled(settings: &Settings) -> bool {
    settings
        .get("mix")
        .and_then(|v| v.get("bounce"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn s(text: impl ToString) -> String {
    text.to_string()
}

pub(crate) fn resolve_bin(bin: &str) -> PathBuf {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    #[cfg(unix)]
    for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let candidate = Path::new(dir).join(bin);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(bin)
}

/// Whether `bin` resolves on disk and exits 0 when invoked with `flag`.
pub(crate) fn probe_tool(bin: &str, flag: &str) -> bool {
    let resolved = resolve_bin(bin);
    Command::new(&resolved)
        .arg(flag)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn run(bin: &str, args: &[String], code: &'static str) -> Result<Vec<u8>, MixError> {
    let resolved = resolve_bin(bin);
    let out = Command::new(&resolved).args(args).output().map_err(|e| {
        let code = match bin {
            "ffprobe" => "no_ffprobe",
            "sox" => "no_sox",
            _ => "no_ffmpeg",
        };
        if e.kind() == std::io::ErrorKind::NotFound {
            MixError::Config {
                code,
                why: format!("{bin} was not found on PATH"),
            }
        } else {
            MixError::Config {
                code: "mix_config",
                why: format!("{bin}: {e}"),
            }
        }
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(MixError::failed(
            code,
            format!("{bin} failed: {}", stderr.trim()),
        ));
    }
    Ok(out.stdout)
}

fn blob_path(ws: &Workspace, hash: &Hash32) -> Result<PathBuf, MixError> {
    let path = ws.store().path(BlobKind::Audio, hash);
    if !path.is_file() {
        return Err(MixError::failed(
            "bad_input",
            format!("take audio {hash} is not in the store"),
        ));
    }
    Ok(path)
}

fn sec_to_samples(secs: f64) -> usize {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    (secs * MIX_RATE as f64).round() as usize
}

fn decode_to_mix_rate(path: &Path) -> Result<Vec<f32>, MixError> {
    let buf = codec::decode_file(path)
        .map_err(|e| MixError::failed("mix_failed", format!("decoding {}: {e}", path.display())))?;
    codec::resample_mono(&buf.samples, buf.sample_rate, MIX_RATE)
        .map_err(|e| MixError::failed("mix_failed", format!("resampling {}: {e}", path.display())))
}

fn render_speech_slice(ws: &Workspace, slice: &SpeechSlice) -> Result<Vec<f32>, MixError> {
    let raw = blob_path(ws, &slice.hash)?;
    let mut samples = decode_to_mix_rate(&raw)?;
    if (slice.speed - 1.0).abs() > 1e-6 {
        samples = dsp::apply_atempo(&samples, MIX_RATE, slice.speed);
    }
    if let Some(fx) = slice.ffmpeg_fx.as_deref().filter(|f| !f.trim().is_empty()) {
        samples = dsp::apply_ffmpeg_voice_filter(&samples, MIX_RATE, fx)
            .map_err(|e| MixError::failed("mix_failed", format!("voice filter {fx:?}: {e}")))?;
    }
    if let Some(sox) = slice.sox.as_deref().filter(|s| !s.trim().is_empty()) {
        samples = dsp::apply_sox_chain(&samples, MIX_RATE, sox)
            .map_err(|e| MixError::failed("mix_failed", format!("voice fx {sox:?}: {e}")))?;
    }
    let target = sec_to_samples(slice.dur);
    samples.resize(target, 0.0);
    let fi = sec_to_samples(slice.fade_in).min(target / 2);
    let fo = sec_to_samples(slice.fade_out).min(target / 2);
    dsp::apply_fades(&mut samples, fi, fo);
    Ok(samples)
}

fn apply_cue_gain(samples: &mut [f32], cue: &CueSlice) {
    let base = cue.base_gain as f32;
    match cue.track {
        CueKind::Hit => {
            if let Some(tf) = cue.tail_from {
                let split = sec_to_samples(tf);
                let tail = (cue.base_gain * cue.tail_gain) as f32;
                for (i, s) in samples.iter_mut().enumerate() {
                    *s *= if i < split { base } else { tail };
                }
            } else {
                for s in samples.iter_mut() {
                    *s *= base;
                }
            }
        }
        CueKind::Music => {
            let lift = cue.base_gain * cue.pause_gain;
            let delta = lift - cue.base_gain;
            if delta.abs() < 1e-9 || cue.ramp_s <= 0.0 || cue.pauses.is_empty() {
                for s in samples.iter_mut() {
                    *s *= base;
                }
            } else {
                let inv_sr = 1.0 / MIX_RATE as f64;
                let inv_ramp = 1.0 / cue.ramp_s;
                for (i, s) in samples.iter_mut().enumerate() {
                    let t = i as f64 * inv_sr;
                    let mut g = cue.base_gain;
                    for &(lo, hi) in &cue.pauses {
                        let up = ((t - lo) * inv_ramp).clamp(0.0, 1.0);
                        let down = ((t - hi) * inv_ramp).clamp(0.0, 1.0);
                        g += delta * (up - down);
                    }
                    *s *= g as f32;
                }
            }
        }
        CueKind::Bed => {
            for s in samples.iter_mut() {
                *s *= base;
            }
        }
    }
}

fn render_cue_slice(ws: &Workspace, cue: &CueSlice) -> Result<Vec<f32>, MixError> {
    let raw = blob_path(ws, &cue.hash)?;
    let mut samples = decode_to_mix_rate(&raw)?;
    let target = sec_to_samples(cue.dur);
    if target == 0 {
        return Ok(Vec::new());
    }
    if cue.track != CueKind::Hit && samples.len() < target {
        if cue.looped {
            let xfade = sec_to_samples(cue.loop_xfade_s).min(samples.len() / 4);
            samples = dsp::crossfade_loop(&samples, target, xfade);
        } else {
            let fo = sec_to_samples(cue.oneshot_out_s).min(samples.len() / 2);
            dsp::apply_fades(&mut samples, 0, fo);
            samples.resize(target, 0.0);
        }
    } else {
        samples.resize(target, 0.0);
    }
    apply_cue_gain(&mut samples, cue);
    let fi = sec_to_samples(cue.fade_in).min(target / 2);
    let fo = sec_to_samples(cue.fade_out).min(target / 2);
    dsp::apply_fades(&mut samples, fi, fo);
    Ok(samples)
}

fn encode_with_fallback(
    out: &Path,
    work: &Path,
    samples: &[f32],
    cfg: &bm_protocol::MixOutputConfig,
) -> Result<(), MixError> {
    match codec::encode_output(out, samples, MIX_RATE, cfg) {
        Ok(()) => Ok(()),
        Err(ref e) if e == "format_needs_ffmpeg" => {
            let wav = work.join("mixed.wav");
            codec::write_wav_s16(&wav, samples, MIX_RATE, 1)
                .map_err(|e| MixError::failed("mix_failed", format!("writing temp wav: {e}")))?;
            let mut args = vec![
                "-y".into(),
                "-v".into(),
                "error".into(),
                "-i".into(),
                s(wav.display()),
                "-ac".into(),
                cfg.channels.to_string(),
                "-ar".into(),
                cfg.sample_rate.to_string(),
                "-c:a".into(),
                cfg.format.ffmpeg_codec().into(),
            ];
            if cfg.format.uses_bitrate() {
                args.push("-b:a".into());
                args.push(cfg.bitrate.clone());
            }
            args.push(s(out.display()));
            let res = run("ffmpeg", &args, "mix_failed").map(|_| ());
            let _ = fs::remove_file(&wav);
            res
        }
        Err(e) => Err(MixError::failed("mix_failed", format!("encoding mix: {e}"))),
    }
}

fn probe_decode(path: &Path) -> Result<f64, MixError> {
    if let Ok(dur) = codec::probe_duration(path) {
        if dur.is_finite() && dur > 0.0 {
            return Ok(dur);
        }
    }
    // Fallback for formats Symphonia cannot decode (e.g. Opus-in-OGG).
    let probe = vec![
        "-v".into(),
        "error".into(),
        "-show_entries".into(),
        "format=duration".into(),
        "-of".into(),
        "default=nw=1:nk=1".into(),
        s(path.display()),
    ];
    let out = run("ffprobe", &probe, "bad_output")?;
    let text = String::from_utf8_lossy(&out);
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| {
            MixError::failed(
                "bad_output",
                format!("ffprobe read {:?} as the duration", text.trim()),
            )
        })
}

/// Mixes the chapter's takes in-process and builds its cue sheet from the plan
/// the core program returned.
pub(crate) fn render(ws: &Workspace, plan: &MixPlan) -> Result<MixOutput, MixError> {
    let score = super::compose_score(ws, plan)?;
    if !bounce_enabled(ws.settings()) {
        return Ok(MixOutput {
            audio: None,
            sheet: plan.sheet.clone(),
            score,
        });
    }
    let chapter = plan.chapter;
    let total_samples = sec_to_samples(plan.total);
    let mut voice = vec![0.0f32; total_samples];
    let mut bed = vec![0.0f32; total_samples];
    let mut music = vec![0.0f32; total_samples];
    let mut hit = vec![0.0f32; total_samples];

    for slice in &plan.speech {
        let buf = render_speech_slice(ws, slice)?;
        dsp::mix_into(&mut voice, &buf, sec_to_samples(slice.start));
    }
    for cue in &plan.cues {
        let buf = render_cue_slice(ws, cue)?;
        let offset = sec_to_samples(cue.start);
        match cue.track {
            CueKind::Bed => dsp::mix_into(&mut bed, &buf, offset),
            CueKind::Music => dsp::mix_into(&mut music, &buf, offset),
            CueKind::Hit => dsp::mix_into(&mut hit, &buf, offset),
        }
    }

    let mut under = bed;
    for (u, m) in under.iter_mut().zip(music.iter()) {
        *u += *m;
    }
    let mut key = voice.clone();
    if let Some(title_end) = plan.title_end.filter(|&t| t > 0.0) {
        if (plan.duck.head_key - 1.0).abs() > 1e-9 {
            let cut = sec_to_samples(title_end).min(key.len());
            let scale = plan.duck.head_key as f32;
            for sample in &mut key[..cut] {
                *sample *= scale;
            }
        }
    }
    dsp::sidechain_compress(
        &mut under,
        &key,
        MIX_RATE,
        plan.duck.threshold,
        plan.duck.ratio,
        f64::from(plan.duck.attack_ms),
        f64::from(plan.duck.release_ms),
    );

    let mut mixed = voice;
    for (i, sample) in mixed.iter_mut().enumerate() {
        *sample += under[i] + hit[i];
    }
    dsp::loudnorm_and_limit(&mut mixed, MIX_RATE, plan.loudness, plan.peak_db);

    let output_cfg = bm_protocol::MixOutputConfig::from_settings_value(
        ws.settings().get("mix.output"),
    )
    .map_err(|e| MixError::failed("mix_failed", format!("bad mix.output settings: {e:#}")))?;
    let ext = output_cfg.format.ext();

    let tmp_base = ws.dir().join(".mix-tmp");
    fs::create_dir_all(&tmp_base)
        .map_err(|e| MixError::failed("mix_failed", format!("making a scratch folder: {e}")))?;
    let dir = tempfile::tempdir_in(&tmp_base)
        .map_err(|e| MixError::failed("mix_failed", format!("making a scratch folder: {e}")))?;
    let out = dir.path().join(format!("out.{ext}"));
    encode_with_fallback(&out, dir.path(), &mixed, &output_cfg)?;

    let probed = probe_decode(&out)?;
    if (probed - plan.total).abs() > 0.25 + 0.02 * plan.total {
        return Err(MixError::failed(
            "bad_output",
            format!(
                "the mix is {probed:.3}s, not near the planned {:.3}s",
                plan.total
            ),
        ));
    }
    let bytes = fs::read(&out)
        .map_err(|e| MixError::failed("mix_failed", format!("reading the mix: {e}")))?;
    let audio = ws
        .store()
        .put(BlobKind::Audio, &bytes)
        .map_err(|e| MixError::failed("mix_failed", format!("storing the mix: {e:#}")))?;
    Ok(MixOutput {
        audio: Some(ChapterAudio {
            chapter,
            audio,
            format: ext.to_owned(),
            duration: probed,
        }),
        sheet: plan.sheet.clone(),
        score,
    })
}

fn check_audio_total(ws: &Workspace, unit: &Unit, value: &Value, total: f64) -> Result<(), String> {
    let Unit::Chapter { id: chapter } = *unit else {
        return Err("ChapterAudio runs on a chapter".to_owned());
    };
    let audio: ChapterAudio =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a ChapterAudio: {e}"))?;
    if audio.chapter != chapter {
        return Err(format!(
            "ChapterAudio names chapter {}, not {chapter}",
            audio.chapter
        ));
    }
    let expected_format = bm_protocol::MixOutputConfig::from_settings_value(
        ws.settings().get("mix.output"),
    )
    .map_err(|e| format!("bad mix.output settings: {e:#}"))?
    .format
    .ext();
    if audio.format != expected_format {
        return Err(format!(
            "ChapterAudio format {:?} is not {expected_format}",
            audio.format
        ));
    }
    if audio.audio.kind != BlobKind::Audio {
        return Err("ChapterAudio.audio is not an audio blob".to_owned());
    }
    ws.store()
        .get(BlobKind::Audio, &audio.audio.hash)
        .map_err(|e| format!("{e:#}"))?;
    let path = ws.store().path(BlobKind::Audio, &audio.audio.hash);
    let probed = probe_decode(&path).map_err(|e| e.message().to_owned())?;
    if (probed - total).abs() > 0.25 + 0.02 * total {
        return Err(format!(
            "ChapterAudio duration {probed:.3}s is not near the plan's {total:.3}s"
        ));
    }
    Ok(())
}

/// Checks a `ChapterAudio` against the plan the core program makes from the
/// step input: it decodes, its format and blob are right, and its duration is
/// near the plan's.
pub(crate) fn check_audio(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    chain: &Chain,
    input: &Value,
) -> Result<(), String> {
    let plan = plan(ws, chain, input)?;
    check_audio_total(ws, unit, value, plan.total)
}

/// Checks a `ChapterAudio` against a plan already made in this run.
pub(crate) fn check_audio_plan(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    plan: &MixPlan,
) -> Result<(), String> {
    check_audio_total(ws, unit, value, plan.total)
}

/// Checks a `CueSheet`: one timed cue per script cue, in time order, from 0.
pub(crate) fn check_cue_sheet(unit: &Unit, value: &Value, input: &Value) -> Result<(), String> {
    let Unit::Chapter { id: chapter } = *unit else {
        return Err("CueSheet runs on a chapter".to_owned());
    };
    let sheet: CueSheet =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a CueSheet: {e}"))?;
    if sheet.chapter != chapter {
        return Err(format!(
            "CueSheet names chapter {}, not {chapter}",
            sheet.chapter
        ));
    }
    let script: Script =
        serde_json::from_value(input.get("Script").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("not a Script: {e}"))?;
    if sheet.cues.len() != script.cues.len() {
        return Err(format!(
            "CueSheet has {} cues, not the script's {}",
            sheet.cues.len(),
            script.cues.len()
        ));
    }
    let mut last = 0.0f64;
    let mut want = script.cues;
    for (at, timed) in sheet.cues.iter().enumerate() {
        if !timed.at.is_finite() || timed.at < 0.0 {
            return Err(format!("cue {} at is not a time from 0", at + 1));
        }
        if timed.at + 1e-9 < last {
            return Err("the cue sheet is not in time order".to_owned());
        }
        last = timed.at;
        let Some(pos) = want.iter().position(|cue| *cue == timed.cue) else {
            return Err(format!("cue {} is not a cue of the script", at + 1));
        };
        want.remove(pos);
    }
    Ok(())
}
