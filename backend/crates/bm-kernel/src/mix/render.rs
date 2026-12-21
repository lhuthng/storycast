use super::*;

use super::graph::{cue_slice_graph, mix_graph, music_gain_filter};
use super::timeline::{cue_sheet, plan, Plan};

pub(crate) struct MixOutput {
    pub audio: ChapterAudio,
    pub sheet: CueSheet,
}

fn s(text: impl ToString) -> String {
    text.to_string()
}

fn run(bin: &str, args: &[String], code: &'static str) -> Result<Vec<u8>, MixError> {
    let out = Command::new(bin).args(args).output().map_err(|e| {
        let code = match bin {
            "ffprobe" => "no_ffprobe",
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

fn blob_path(ws: &Workspace, audio: &BlobRef) -> Result<PathBuf, MixError> {
    let path = ws.store().path(BlobKind::Audio, &audio.hash);
    if !path.is_file() {
        return Err(MixError::failed(
            "bad_input",
            format!("take audio {} is not in the store", audio.hash),
        ));
    }
    Ok(path)
}

fn place(slices: &[Slice], out: &Path, total: f64) -> Result<(), MixError> {
    if slices.is_empty() {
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
    let mut chains: Vec<String> = Vec::new();
    for (n, slice) in slices.iter().enumerate() {
        args.push("-i".into());
        args.push(s(slice.path.display()));
        let fi = slice.fade_in.clamp(0.0, slice.dur / 2.0);
        let fo = slice.fade_out.clamp(0.0, slice.dur / 2.0);
        let mut chain: Vec<String> = Vec::new();
        if fi > 0.0 {
            chain.push(format!("afade=t=in:st=0:d={fi:.3}"));
        }
        if fo > 0.0 {
            chain.push(format!(
                "afade=t=out:st={:.3}:d={fo:.3}",
                (slice.dur - fo).max(0.0)
            ));
        }
        let ms = (slice.start.max(0.0) * 1000.0).round() as i64;
        chain.push(format!("adelay={ms}|{ms}"));
        chains.push(format!("[{n}:a]{}[s{n}]", chain.join(",")));
    }
    let mut filters = chains.join(";");
    if slices.len() == 1 {
        filters.push_str(&format!(
            ";[s0]apad=whole_dur={total:.3},atrim=end={total:.3},aformat=sample_rates=48000:channel_layouts=mono[out]"
        ));
    } else {
        let labels: String = (0..slices.len()).map(|n| format!("[s{n}]")).collect();
        filters.push_str(&format!(
            ";{labels}amix=inputs={}:normalize=0,apad=whole_dur={total:.3},atrim=end={total:.3},aformat=sample_rates=48000:channel_layouts=mono[out]",
            slices.len()
        ));
    }
    args.push("-filter_complex".into());
    args.push(filters);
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

fn plan_from_input(input: &Value) -> Result<(Plan, MixSettings), MixError> {
    let script_json = input
        .get("Script")
        .cloned()
        .ok_or_else(|| MixError::failed("bad_input", "merge.mix has no Script"))?;
    let script: Script = serde_json::from_value(script_json)
        .map_err(|e| MixError::failed("bad_input", format!("not a Script: {e}")))?;
    let takes: Vec<Take> =
        serde_json::from_value(input.get("Takes").cloned().unwrap_or(Value::Null))
            .map_err(|e| MixError::failed("bad_input", format!("not a list of Take: {e}")))?;
    let sound_takes: Vec<SoundTake> =
        serde_json::from_value(input.get("SoundTakes").cloned().unwrap_or(Value::Null))
            .map_err(|e| MixError::failed("bad_input", format!("not a list of SoundTake: {e}")))?;
    let mix = MixSettings::from_json(input.get("mix").unwrap_or(&Value::Null));
    let timeline = plan(&script, &takes, &sound_takes, &mix)?;
    Ok((timeline, mix))
}

struct Slice {
    path: PathBuf,
    start: f64,
    dur: f64,
    fade_in: f64,
    fade_out: f64,
}

/// Mixes the chapter's takes to one MP3 and builds its cue sheet.
pub(crate) fn render(ws: &Workspace, input: &Value) -> Result<MixOutput, MixError> {
    let (plan, mix) = plan_from_input(input)?;
    let chapter = plan.chapter;
    let dir = tempfile::tempdir()
        .map_err(|e| MixError::failed("mix_failed", format!("making a scratch folder: {e}")))?;
    let work = dir.path();
    // The voice track.
    let mut voice_slices = Vec::new();
    for (i, item) in plan.speech.iter().enumerate() {
        let raw = blob_path(ws, &item.take.audio)?;
        let len = (item.end - item.start).max(0.0);
        let out = work.join(format!("v{i}.wav"));
        let mut chain =
            String::from("aresample=48000,aformat=sample_rates=48000:channel_layouts=mono");
        if (mix.speed - 1.0).abs() > 1e-9 {
            chain.push_str(&format!(",atempo={:.6}", mix.speed));
        }
        chain.push_str(&format!(
            ",apad=whole_dur={len:.6},atrim=end={len:.6},asetpts=PTS-STARTPTS"
        ));
        let args = vec![
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-i".into(),
            s(raw.display()),
            "-af".into(),
            chain,
            "-ar".into(),
            "48000".into(),
            "-ac".into(),
            "1".into(),
            s(out.display()),
        ];
        run("ffmpeg", &args, "mix_failed")?;
        voice_slices.push(Slice {
            path: out,
            start: item.start,
            dur: len,
            fade_in: mix.fades.voice_s,
            fade_out: mix.fades.voice_s,
        });
    }
    let voice = work.join("voice.wav");
    place(&voice_slices, &voice, plan.total)?;
    // The cue layers.
    let mut bed_slices = Vec::new();
    let mut music_slices = Vec::new();
    let mut hit_slices = Vec::new();
    for (i, cue) in plan.cues.iter().enumerate() {
        let len = (cue.play_end - cue.at).max(0.0);
        if len <= 0.001 {
            continue;
        }
        let raw = blob_path(ws, &cue.take.take.audio)?;
        let base = mix.levels.of(cue.cue.kind) * cue.take.level.max(0.0);
        let gain = match cue.cue.kind {
            CueKind::Hit => match cue.tail_from {
                Some(cut) => format!(
                    "volume=volume='if(lt(t,{cut:.6}),{base:.6},{:.6})':eval=frame",
                    base * mix.tail_gain.max(0.0)
                ),
                None => format!("volume={base:.6}"),
            },
            CueKind::Music => {
                let pauses: Vec<(f64, f64)> = plan
                    .beats
                    .iter()
                    .filter_map(|(a, b)| {
                        let lo = a.max(cue.at) - cue.at;
                        let hi = b.min(cue.play_end) - cue.at;
                        (hi > lo + 1e-9).then_some((lo, hi))
                    })
                    .collect();
                music_gain_filter(base, mix.music.pause_gain, mix.music.ramp_s, &pauses)
            }
            CueKind::Bed => format!("volume={base:.6}"),
        };
        let graph = cue_slice_graph(
            cue.cue.kind,
            len,
            cue.take.take.duration,
            cue.take.looped,
            &gain,
            &mix.fades,
        );
        let out = work.join(format!("c{i}.wav"));
        let args = vec![
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-i".into(),
            s(raw.display()),
            "-filter_complex".into(),
            graph,
            "-map".into(),
            "[out]".into(),
            "-ar".into(),
            "48000".into(),
            "-ac".into(),
            "1".into(),
            s(out.display()),
        ];
        run("ffmpeg", &args, "mix_failed")?;
        let slice = Slice {
            path: out,
            start: cue.at,
            dur: len,
            fade_in: cue.fade_in,
            fade_out: cue.fade_out,
        };
        match cue.cue.kind {
            CueKind::Bed => bed_slices.push(slice),
            CueKind::Music => music_slices.push(slice),
            CueKind::Hit => hit_slices.push(slice),
        }
    }
    let bed = work.join("bed.wav");
    place(&bed_slices, &bed, plan.total)?;
    let music = work.join("music.wav");
    place(&music_slices, &music, plan.total)?;
    let hit = work.join("hit.wav");
    place(&hit_slices, &hit, plan.total)?;
    // The mix and the mp3.
    let graph = mix_graph(plan.title_end, &mix.duck, mix.loudness, mix.peak_db);
    let out = work.join("out.mp3");
    let args = vec![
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
        graph,
        "-map".into(),
        "[out]".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        "48000".into(),
        "-c:a".into(),
        "libmp3lame".into(),
        "-b:a".into(),
        "48k".into(),
        s(out.display()),
    ];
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
    let sheet = cue_sheet(&plan);
    Ok(MixOutput {
        audio: ChapterAudio {
            chapter,
            audio,
            format: "mp3".to_owned(),
            duration: probed,
        },
        sheet,
    })
}

/// Checks a `ChapterAudio`: it decodes, its format and blob are right, and its
/// duration is near the plan's.
pub(crate) fn check_audio(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    input: &Value,
) -> Result<(), String> {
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
    if audio.format != "mp3" {
        return Err(format!("ChapterAudio format {:?} is not mp3", audio.format));
    }
    if audio.audio.kind != BlobKind::Audio {
        return Err("ChapterAudio.audio is not an audio blob".to_owned());
    }
    ws.store()
        .get(BlobKind::Audio, &audio.audio.hash)
        .map_err(|e| format!("{e:#}"))?;
    let path = ws.store().path(BlobKind::Audio, &audio.audio.hash);
    let probed = probe_decode(&path).map_err(|e| e.message().to_owned())?;
    let (plan, _) = plan_from_input(input).map_err(|e| e.message().to_owned())?;
    if (probed - plan.total).abs() > 0.25 + 0.02 * plan.total {
        return Err(format!(
            "ChapterAudio duration {probed:.3}s is not near the plan's {:.3}s",
            plan.total
        ));
    }
    Ok(())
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
