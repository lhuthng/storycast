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

const PLACE_BATCH: usize = 24;

fn place_single(inputs: &[PathBuf], filter: &str, out: &Path) -> Result<(), MixError> {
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

/// Parses the standard per-input chain + `amix=inputs=N:normalize=0<tail>`
/// shape emitted by `mix.lua`, returning `(per_input_chains, tail)`.
fn parse_standard_amix(filter: &str, count: usize) -> Option<(Vec<&str>, &str)> {
    if count < 2 {
        return None;
    }
    let parts: Vec<&str> = filter.split(';').collect();
    if parts.len() != count + 1 {
        return None;
    }
    let first = parts[0].strip_prefix("[0:a]")?;
    let label_open = first.rfind('[')?;
    let label_body = first[label_open + 1..].strip_suffix(']')?;
    let prefix = label_body.strip_suffix('0')?;
    if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let mut chains = Vec::with_capacity(count);
    for (i, part) in parts.iter().take(count).enumerate() {
        let head = format!("[{i}:a]");
        let foot = format!("[{prefix}{i}]");
        let body = part.strip_prefix(&head)?.strip_suffix(&foot)?;
        chains.push(body);
    }
    let mut expected = String::new();
    for i in 0..count {
        expected.push_str(&format!("[{prefix}{i}]"));
    }
    expected.push_str(&format!("amix=inputs={count}:normalize=0"));
    let tail = parts[count].strip_prefix(&expected)?;
    if !tail.ends_with("[out]") {
        return None;
    }
    Some((chains, tail))
}

fn place_chunked(
    inputs: &[PathBuf],
    chains: &[&str],
    tail: &str,
    out: &Path,
) -> Result<(), MixError> {
    let dir = out.parent().unwrap_or_else(|| Path::new("."));
    let stem = out
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("track");
    let mut round_files = Vec::new();
    for (b, (in_chunk, ch_chunk)) in inputs
        .chunks(PLACE_BATCH)
        .zip(chains.chunks(PLACE_BATCH))
        .enumerate()
    {
        let batch_out = dir.join(format!("{stem}_r0_b{b}.wav"));
        let filter = if in_chunk.len() == 1 {
            format!("[0:a]{}[out]", ch_chunk[0])
        } else {
            let mut parts = Vec::with_capacity(in_chunk.len() + 1);
            let mut labels = String::new();
            for (j, body) in ch_chunk.iter().enumerate() {
                parts.push(format!("[{j}:a]{body}[s{j}]"));
                labels.push_str(&format!("[s{j}]"));
            }
            parts.push(format!(
                "{labels}amix=inputs={}:normalize=0[out]",
                in_chunk.len()
            ));
            parts.join(";")
        };
        place_single(in_chunk, &filter, &batch_out)?;
        round_files.push(batch_out);
    }
    let mut round = 1usize;
    while round_files.len() > PLACE_BATCH {
        let mut next_round = Vec::new();
        for (b, chunk) in round_files.chunks(PLACE_BATCH).enumerate() {
            if chunk.len() == 1 {
                next_round.push(chunk[0].clone());
                continue;
            }
            let batch_out = dir.join(format!("{stem}_r{round}_b{b}.wav"));
            let mut labels = String::new();
            for j in 0..chunk.len() {
                labels.push_str(&format!("[{j}:a]"));
            }
            let filter = format!("{labels}amix=inputs={}:normalize=0[out]", chunk.len());
            place_single(chunk, &filter, &batch_out)?;
            for f in chunk {
                let _ = fs::remove_file(f);
            }
            next_round.push(batch_out);
        }
        round_files = next_round;
        round += 1;
    }
    let final_filter = if round_files.len() == 1 {
        match tail.strip_prefix(',') {
            Some(rest) => format!("[0:a]{rest}"),
            None => "[0:a]anull[out]".to_owned(),
        }
    } else {
        let mut labels = String::new();
        for j in 0..round_files.len() {
            labels.push_str(&format!("[{j}:a]"));
        }
        format!(
            "{labels}amix=inputs={}:normalize=0{tail}",
            round_files.len()
        )
    };
    let res = place_single(&round_files, &final_filter, out);
    for f in &round_files {
        let _ = fs::remove_file(f);
    }
    res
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
    if inputs.len() > PLACE_BATCH {
        if let Some((chains, tail)) = parse_standard_amix(filter, inputs.len()) {
            return place_chunked(inputs, &chains, tail, out);
        }
    }
    place_single(inputs, filter, out)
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
    // Keep scratch WAVs on disk under the workspace instead of `/tmp` (tmpfs on Linux).
    let tmp_base = ws.dir().join(".mix-tmp");
    fs::create_dir_all(&tmp_base)
        .map_err(|e| MixError::failed("mix_failed", format!("making a scratch folder: {e}")))?;
    let dir = tempfile::tempdir_in(&tmp_base)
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
            let _ = fs::remove_file(&ffmpeg_out);
        }
        voice_files.push(out);
    }
    let voice = work.join("voice.wav");
    place(&voice_files, &plan.voice, &voice, plan.total)?;
    for f in &voice_files {
        let _ = fs::remove_file(f);
    }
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
    for f in &bed_files {
        let _ = fs::remove_file(f);
    }
    let music = work.join("music.wav");
    place(&music_files, &plan.music, &music, plan.total)?;
    for f in &music_files {
        let _ = fs::remove_file(f);
    }
    let hit = work.join("hit.wav");
    place(&hit_files, &plan.hit, &hit, plan.total)?;
    for f in &hit_files {
        let _ = fs::remove_file(f);
    }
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
