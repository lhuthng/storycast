use super::plan::MixPlan;
use super::*;

use crate::chain::Chain;
use crate::contracts::CueKind;
use crate::keys::Hash32;

pub(crate) struct MixOutput {
    pub audio: ChapterAudio,
    pub sheet: CueSheet,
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

fn place(inputs: &[PathBuf], filter: &str, out: &Path, total: f64) -> Result<(), MixError> {
    if inputs.is_empty() {
        let args = vec![
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("anullsrc=r=48000:cl=mono:d={total:.3}"),
            "-ar".into(),
            "48000".into(),
            "-ac".into(),
            "1".into(),
            s(out.display()),
        ];
        return run("ffmpeg", &args, "mix_failed").map(|_| ());
    }
    let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into()];
    for path in inputs {
        args.push("-i".into());
        args.push(s(path.display()));
    }
    args.push("-filter_complex".into());
    args.push(filter.to_owned());
    args.push("-map".into());
    args.push("[out]".into());
    args.push("-ar".into());
    args.push("48000".into());
    args.push("-ac".into());
    args.push("1".into());
    args.push(s(out.display()));
    run("ffmpeg", &args, "mix_failed").map(|_| ())
}

fn probe_decode(path: &Path) -> Result<f64, MixError> {
    let decode = vec![
        "-v".into(),
        "error".into(),
        "-i".into(),
        s(path.display()),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];
    run("ffmpeg", &decode, "bad_output")?;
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

/// Mixes the chapter's takes to one MP3 and builds its cue sheet from the
/// plan the core program returned.
pub(crate) fn render(ws: &Workspace, plan: &MixPlan) -> Result<MixOutput, MixError> {
    let chapter = plan.chapter;
    let dir = tempfile::tempdir()
        .map_err(|e| MixError::failed("mix_failed", format!("making a scratch folder: {e}")))?;
    let work = dir.path();
    // The voice track.
    let mut voice_files = Vec::with_capacity(plan.speech.len());
    for (i, item) in plan.speech.iter().enumerate() {
        let raw = blob_path(ws, &item.hash)?;
        let out = work.join(format!("v{i}.wav"));
        let sox_effects: Vec<String> = item
            .sox
            .as_deref()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let ffmpeg_out = if sox_effects.is_empty() {
            out.clone()
        } else {
            work.join(format!("v{i}.pre.wav"))
        };
        let args = vec![
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-i".into(),
            s(raw.display()),
            "-af".into(),
            item.chain.clone(),
            "-ar".into(),
            "48000".into(),
            "-ac".into(),
            "1".into(),
            s(ffmpeg_out.display()),
        ];
        run("ffmpeg", &args, "mix_failed")?;
        if !sox_effects.is_empty() {
            let mut sox_args = vec![s(ffmpeg_out.display()), s(out.display())];
            sox_args.extend(sox_effects);
            run("sox", &sox_args, "mix_failed")?;
        }
        voice_files.push(out);
    }
    let voice = work.join("voice.wav");
    place(&voice_files, &plan.voice, &voice, plan.total)?;
    // The cue layers.
    let mut bed_files = Vec::new();
    let mut music_files = Vec::new();
    let mut hit_files = Vec::new();
    for (i, cue) in plan.cues.iter().enumerate() {
        let raw = blob_path(ws, &cue.hash)?;
        let out = work.join(format!("c{i}.wav"));
        let args = vec![
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-i".into(),
            s(raw.display()),
            "-filter_complex".into(),
            cue.graph.clone(),
            "-map".into(),
            "[out]".into(),
            "-ar".into(),
            "48000".into(),
            "-ac".into(),
            "1".into(),
            s(out.display()),
        ];
        run("ffmpeg", &args, "mix_failed")?;
        match cue.track {
            CueKind::Bed => bed_files.push(out),
            CueKind::Music => music_files.push(out),
            CueKind::Hit => hit_files.push(out),
        }
    }
    let bed = work.join("bed.wav");
    place(&bed_files, &plan.bed, &bed, plan.total)?;
    let music = work.join("music.wav");
    place(&music_files, &plan.music, &music, plan.total)?;
    let hit = work.join("hit.wav");
    place(&hit_files, &plan.hit, &hit, plan.total)?;
    // The mix and final output encode.
    let output_cfg = bm_protocol::MixOutputConfig::from_settings_value(
        ws.settings().get("mix.output"),
    )
    .map_err(|e| MixError::failed("mix_failed", format!("bad mix.output settings: {e:#}")))?;
    let ext = output_cfg.format.ext();
    let out = work.join(format!("out.{ext}"));
    let mut args = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        s(voice.display()),
        "-i".into(),
        s(bed.display()),
        "-i".into(),
        s(music.display()),
        "-i".into(),
        s(hit.display()),
        "-filter_complex".into(),
        plan.graph.clone(),
        "-map".into(),
        "[out]".into(),
        "-ac".into(),
        output_cfg.channels.to_string(),
        "-ar".into(),
        output_cfg.sample_rate.to_string(),
        "-c:a".into(),
        output_cfg.format.ffmpeg_codec().into(),
    ];
    if output_cfg.format.uses_bitrate() {
        args.push("-b:a".into());
        args.push(output_cfg.bitrate.clone());
    }
    args.push(s(out.display()));
    run("ffmpeg", &args, "mix_failed")?;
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
        audio: ChapterAudio {
            chapter,
            audio,
            format: ext.to_owned(),
            duration: probed,
        },
        sheet: plan.sheet.clone(),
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
