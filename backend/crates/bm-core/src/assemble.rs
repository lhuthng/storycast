//! Stage 3/4 — segment planning, concatenation and the final mix.

mod cues;
mod mood;
mod plan;
mod renderplan;
mod wav;

pub use self::cues::{cues_path, write as write_cues, Cue, Cues, CUES_VERSION};
pub use self::mood::{mood_palette, Delivery, Mood};
pub use self::plan::{
    character_has_lines, drop_headline, expected_wavs, is_headline, pick_exact, pick_rendered,
    pick_rendered_excluding, plan_render, rendered_segments, script_line_for, segment_miss,
    segments_complete, title_speech, title_speech_for_script, Planned, RenderUnit,
    RenderedSegment, Run, TitleSpeech, MAX_SEGMENT_BYTES,
};
pub use self::renderplan::{
    reconcile, reconcile_with, take_file, take_key, PlanUpdate, RenderPlan, Take, TakeQuality,
    PLAN_VERSION, TAKE_EXTENSIONS,
};
pub use self::wav::{
    read_wav, sample_rate_for, silent_wav, wav_info, wav_seconds, write_wav, Wav, GEMINI_RATE,
    VIENEU_RATE,
};
use crate::util::head_chars;
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

// ---------------------------------------------------------------------------

/// Concatenate WAVs, optionally inserting `gap_ms` of silence between turns.
pub fn concat_wavs(files: &[PathBuf], out: &Path, gap_ms: u32) -> Result<()> {
    let mut params: Option<(u16, u32, u16)> = None;
    let mut frames: Vec<u8> = Vec::new();
    let mut gap: Vec<u8> = Vec::new();

    for f in files {
        let w = read_wav(f)?;
        let p = (w.channels, w.sample_rate, w.bits);
        match params {
            None => params = Some(p),
            Some(prev) if prev != p => anyhow::bail!(
                "{}: {p:?} != {prev:?} (mixed engines/rates — use per-engine seg dirs)",
                f.display()
            ),
            _ => {}
        }
        if gap_ms > 0 && !frames.is_empty() {
            if gap.is_empty() {
                let n = (w.sample_rate * gap_ms / 1000) as usize;
                gap = vec![0u8; n * w.channels as usize * (w.bits as usize / 8)];
            }
            frames.extend_from_slice(&gap);
        }
        frames.extend_from_slice(&w.data);
    }

    let (channels, sample_rate, bits) =
        params.ok_or_else(|| anyhow::anyhow!("no segments to concatenate"))?;
    write_wav(
        out,
        &Wav {
            channels,
            sample_rate,
            bits,
            data: frames,
        },
    )?;
    Ok(())
}

/// Concatenate a timeline, honouring each slot's own gap.
pub fn concat_slots(slots: &[crate::ambience::Slot], out: &Path) -> Result<()> {
    let mut params: Option<(u16, u32, u16)> = None;
    let mut frames: Vec<u8> = Vec::new();

    for (i, slot) in slots.iter().enumerate() {
        let w = read_wav(&slot.wav)?;
        let p = (w.channels, w.sample_rate, w.bits);
        match params {
            None => params = Some(p),
            Some(prev) if prev != p => anyhow::bail!(
                "{}: {p:?} != {prev:?} (mixed engines/rates — use per-engine seg dirs)",
                slot.wav.display()
            ),
            _ => {}
        }
        frames.extend_from_slice(&w.data);
        let trailing = if i + 1 < slots.len() {
            slot.gap_ms
        } else {
            slot.inject_ms
        };
        if trailing > 0 {
            let n = (w.sample_rate * trailing / 1000) as usize;
            frames.resize(
                frames.len() + n * w.channels as usize * (w.bits as usize / 8),
                0,
            );
        }
    }

    let (channels, sample_rate, bits) =
        params.ok_or_else(|| anyhow::anyhow!("no segments to concatenate"))?;
    write_wav(
        out,
        &Wav {
            channels,
            sample_rate,
            bits,
            data: frames,
        },
    )?;
    Ok(())
}

/// Whether this host can run the merge stage's encoder. Public so the worker
pub fn ffmpeg_available() -> bool {
    tool_available("ffmpeg", "-version")
}

/// Whether this host can run the merge stage's *voice treatment* engine. The
pub fn sox_available() -> bool {
    tool_available("sox", "--version")
}

fn tool_available(bin: &str, probe: &str) -> bool {
    Command::new(bin)
        .arg(probe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_ffmpeg(args: &[&str]) -> Result<()> {
    let out = Command::new("ffmpeg")
        .args(args)
        .output()
        .context("spawning ffmpeg")?;
    if !out.status.success() {
        anyhow::bail!(
            "ffmpeg failed: {}",
            head_chars(&String::from_utf8_lossy(&out.stderr), 300)
        );
    }
    Ok(())
}

/// Encode one take's wav to the storage tier's mp3.
pub fn encode_mp3(wav: &Path, mp3: &Path, kbps: u32) -> Result<()> {
    let kbps_arg = format!("{kbps}k");
    let src = wav.to_string_lossy().into_owned();
    let dst = mp3.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-nostdin",
        "-y",
        "-loglevel",
        "error",
        "-i",
        &src,
        "-ac",
        "1",
        "-ar",
        "48000",
        "-c:a",
        "libmp3lame",
        "-b:a",
        &kbps_arg,
        "-write_xing",
        "0",
        "-id3v2_version",
        "0",
        "-map_metadata",
        "-1",
        &dst,
    ])
}

/// Decode a stored take into a PCM wav the mixer can read, when the storage
pub fn decode_take(path: &Path, scratch: &Path) -> Result<PathBuf> {
    // The sniff is the header probe, not the extension: a `.wav` name holding
    let head = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        return Ok(path.to_path_buf());
    }
    std::fs::create_dir_all(scratch)
        .with_context(|| format!("creating take scratch {}", scratch.display()))?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "take".into());
    let dst = scratch.join(stem).with_extension("wav");
    let src = path.to_string_lossy().into_owned();
    let out = dst.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-nostdin",
        "-y",
        "-loglevel",
        "error",
        "-i",
        &src,
        "-ac",
        "1",
        "-ar",
        "48000",
        "-c:a",
        "pcm_s16le",
        &out,
    ])?;
    Ok(dst)
}

/// Pair every wav the renderer produced with the scene, mood and speaker the
fn plan_turns(
    planned: &Planned,
    wavs: &[PathBuf],
    local: bool,
    titled: bool,
    cfg: &crate::ambience::SceneMap,
    pool: &crate::audio_pool::ClipPool,
) -> Result<Vec<crate::ambience::Turn>> {
    use crate::ambience::Turn;
    let segments = &planned.speech;
    // Count before indexing: the take list is the *recorded* render plan,
    let turns = titled as usize
        + if local {
            planned.runs().len()
        } else {
            segments.len()
        };
    if turns != wavs.len() {
        anyhow::bail!(
            "timeline has {} turns for {} rendered segments — the render plan and \
             the timeline disagree, so the layers would land on the wrong lines",
            turns,
            wavs.len()
        );
    }
    let mut out: Vec<Turn> = Vec::new();

    if titled {
        // The headline opens the chapter before any scene is established: the
        out.push(Turn {
            wav: wavs[0].clone(),
            scene: String::new(),
            music: String::new(),
            speaker: "Narrator".into(),
            injects: Vec::new(),
        });
    }

    if local {
        let rs = planned.runs();
        let scenes = crate::ambience::run_scenes(segments, &rs);
        let musics = crate::ambience::run_music(segments, &rs, cfg);
        for (i, run) in rs.iter().enumerate() {
            out.push(Turn {
                wav: wavs[i + titled as usize].clone(),
                scene: scenes[i].clone(),
                music: musics[i].clone(),
                speaker: run.speaker.clone(),
                // Every directive that fires at a piece of this run, in order.
                injects: run
                    .idx
                    .iter()
                    .flat_map(|j| {
                        crate::ambience::injects_of(
                            &planned.fires[*j],
                            pool,
                            cfg.layers.inject.default_hold_s,
                        )
                    })
                    .collect(),
            });
        }
    } else {
        for (i, s) in segments.iter().enumerate() {
            let scene = s
                .get("scene")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            out.push(Turn {
                wav: wavs[i + titled as usize].clone(),
                music: crate::ambience::resolve_music(
                    &scene,
                    s.get("music").and_then(|v| v.as_str()),
                    cfg,
                ),
                scene,
                speaker: s
                    .get("speaker")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                injects: crate::ambience::injects_of(
                    &planned.fires[i],
                    pool,
                    cfg.layers.inject.default_hold_s,
                ),
            });
        }
    }

    Ok(out)
}

/// The spoken text of every turn `plan_turns` laid out, in that same order: a
/// caption needs the words, and only the merge holds both the plan and the run.
/// One entry per turn, one line per script segment inside it, because a local
/// engine speaks a whole run of one speaker's lines as a single wav.
fn turn_texts(planned: &Planned, local: bool, title: Option<&TitleSpeech>) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    if let Some(t) = title {
        out.push(vec![t.text.clone()]);
    }
    if local {
        for run in planned.runs() {
            out.push(
                run.idx
                    .iter()
                    .map(|i| self::plan::seg_text(&planned.speech[*i]).to_string())
                    .collect(),
            );
        }
    } else {
        for s in &planned.speech {
            out.push(vec![self::plan::seg_text(s).to_string()]);
        }
    }
    out
}

/// Assemble cached segments into the chapter deliverable.
#[allow(clippy::too_many_arguments)]
pub fn assemble(
    layout: &crate::Layout,
    script_path: &Path,
    cast_path: &Path,
    bible_path: &Path,
    seg_dir: &Path,
    scratch: &Path,
    chapter: u32,
    gap_ms: u32,
    on: crate::ambience::LayerSwitch,
    speed: f64,
    engine: &str,
    assets: &Path,
    takes: Option<&[String]>,
) -> Result<PathBuf> {
    let policy = crate::cast::policy_for_bible(engine, layout);
    let installed = crate::pool::installed_voices(layout);
    let cast = crate::cast::load_cast(
        script_path,
        cast_path,
        bible_path,
        &policy,
        installed.as_ref(),
        false,
    )?;
    let text = std::fs::read_to_string(script_path)
        .with_context(|| format!("reading {}", script_path.display()))?;
    let data: Value = serde_json::from_str(&text)?;
    let segments = data
        .get("segments")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let local = crate::voices::speaks_runs(engine);
    let title = title_speech_for_script(script_path, &cast, &segments);
    // The script as the pipeline plans it: headline dropped, and the sound
    let planned = Planned::plan(&segments);

    let wavs: Vec<PathBuf> = match takes.filter(|t| !t.is_empty()) {
        Some(names) => names.iter().map(|n| seg_dir.join(n)).collect(),
        None => expected_wavs(&planned, &cast, seg_dir, local, title.as_ref())?,
    };
    let missing: Vec<String> = wavs
        .iter()
        .filter(|w| !w.metadata().map(|m| m.len() > 1000).unwrap_or(false))
        .map(|w| {
            w.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        })
        .collect();
    if !missing.is_empty() {
        anyhow::bail!(
            "{} segments missing in {} (e.g. {}): run the render stage first",
            missing.len(),
            seg_dir.display(),
            missing[0]
        );
    }

    std::fs::create_dir_all(scratch)
        .with_context(|| format!("creating scratch {}", scratch.display()))?;

    // The storage tier may hold takes encoded (see [`TakeQuality`]); everything
    let take_scratch = scratch.join("takes");
    let wavs: Vec<PathBuf> =
        crate::util::parallel_map(&wavs, |_, p| decode_take(p, &take_scratch))?;

    // The scene map is read here, not inside the layer pass, because it decides
    let map = crate::ambience::load_map(&assets.join("scene-map.json")).unwrap_or_default();
    // The inject pool is read here rather than at the mix: a sound's `mode` is a
    let inj_pool = crate::audio_pool::load_pool(&assets.join("inject-pool.json"));
    let turns = plan_turns(&planned, &wavs, local, title.is_some(), &map, &inj_pool)?;
    let texts = turn_texts(&planned, local, title.as_ref());
    // A beat is part of the sound design, so a dry chapter does not get one:
    let pauses = if on.none() {
        std::collections::BTreeMap::new()
    } else {
        crate::ambience::plan_pauses(&turns, &map, speed)
    };
    let mut slots = crate::ambience::timeline(&turns, gap_ms, &pauses)?;

    // Inject holds are silence the script asked for, like a planned pause: a
    let inj_takes = crate::ambience::plan_inject_takes(&slots, &inj_pool, chapter);
    let inj_durs = crate::ambience::probe_inject_durs(&inj_takes, assets);
    if on.effects {
        crate::ambience::plan_inject_holds(
            &mut slots,
            &inj_takes,
            &inj_durs,
            speed,
            map.layers.inject.default_hold_s,
        );
    }

    let mut out_path = scratch.join("mix.wav");
    concat_slots(&slots, &out_path)?;

    // Tempo the SPEECH, then place the layers on the delivered clock.
    if (speed - 1.0).abs() > f64::EPSILON {
        let sped = scratch.join("voice-sped.wav");
        run_ffmpeg(&[
            "-y",
            "-loglevel",
            "error",
            "-i",
            &out_path.to_string_lossy(),
            "-filter:a",
            &format!("atempo={speed}"),
            &sped.to_string_lossy(),
        ])?;
        out_path = sped;
        // The layer pass reads `Slot::start`/`end`, so the timeline has to
        crate::ambience::retime(&mut slots, speed);
    }

    if !on.none() {
        let amb_out = scratch.join("mix-amb.wav");
        out_path = crate::ambience::apply_layers(
            &out_path, &slots, chapter, on, &amb_out, scratch, assets, &inj_durs,
        )?;
    }

    // The cue sheet is built here, on the delivered clock: `retime` has run and
    // the layers never move a slot, so these are the seconds the mp3 will have.
    let cues = Cues::build(chapter, &slots, &texts);
    let delivered = if ffmpeg_available() {
        let mp3 = out_path.with_extension("mp3");
        run_ffmpeg(&[
            "-y",
            "-loglevel",
            "error",
            "-i",
            &out_path.to_string_lossy(),
            "-ac",
            "1",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "48k",
            &mp3.to_string_lossy(),
        ])?;
        mp3
    } else {
        out_path
    };
    cues::write(&cues::cues_path(&delivered), &cues)?;
    Ok(delivered)
}

/// Rewrite a chapter's title into the output filename, matching the legacy
pub fn publish(assembled: &Path, layout: &crate::Layout, n: u32) -> Result<PathBuf> {
    let final_path = layout.final_mp3(n);
    if let Some(parent) = final_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    place(assembled, &final_path)
        .with_context(|| format!("publishing to {}", final_path.display()))?;
    // The cue sheet was written beside the mix; it follows the mp3 into output,
    // where the video tool expects `Ch.N - Title.cues.json` next to the audio.
    let sidecar = cues::cues_path(assembled);
    if sidecar.exists() {
        place(&sidecar, &cues::cues_path(&final_path))
            .with_context(|| format!("publishing {}", sidecar.display()))?;
    }
    Ok(final_path)
}

/// Move a file into place. A scratch -> output rename crosses devices when
/// the workspace points output at another volume or a synced folder; the
/// fallback copies through an `.incoming` name and syncs it, so the
/// destination only ever exposes a complete file.
fn place(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => copy_into(from, to),
        Err(e) => Err(e).with_context(|| format!("placing {}", to.display())),
    }
}

/// The cross-device half of [`place`]: copy through an `.incoming` name,
/// sync it, then rename over the destination. The destination only ever
/// exposes a complete file, however slowly the sync runs behind it.
fn copy_into(from: &Path, to: &Path) -> Result<()> {
    let mut name = to
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_default();
    name.push(".incoming");
    let tmp = to.with_file_name(name);
    let copied = std::fs::copy(from, &tmp).and_then(|_| std::fs::File::open(&tmp)?.sync_all());
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("copying {} to {}", from.display(), to.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, to) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("placing {}", to.display()));
    }
    std::fs::remove_file(from).with_context(|| format!("removing {}", from.display()))
}

/// Record a manifest line (JSONL) so every render is auditable, as before.
pub fn manifest_append(path: &Path, record: &Value) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let line = serde_json::to_string(record)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    writeln!(f, "{line}").with_context(|| format!("appending {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bm-assemble-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn concat_inserts_the_requested_gap() {
        let d = tmpdir("concat");
        let a = d.join("a.wav");
        let b = d.join("b.wav");
        silent_wav(&a, 0.10, 24_000).unwrap();
        silent_wav(&b, 0.10, 24_000).unwrap();
        let o = d.join("o.wav");
        concat_wavs(&[a, b], &o, 100).unwrap();
        let w = read_wav(&o).unwrap();
        // 0.10s + 0.10s gap + 0.10s
        assert_eq!(w.frames(), 24_000 * 3 / 10);
    }

    #[test]
    fn concat_refuses_mixed_rates() {
        let d = tmpdir("mixed");
        let a = d.join("a.wav");
        let b = d.join("b.wav");
        silent_wav(&a, 0.05, 24_000).unwrap();
        silent_wav(&b, 0.05, 48_000).unwrap();
        let err = concat_wavs(&[a, b], &d.join("o.wav"), 0).unwrap_err();
        assert!(err.to_string().contains("mixed engines"), "{err}");
    }

    /// A `raw` take is already PCM, so the merge must not spend a process (or a
    #[test]
    fn a_pcm_take_is_returned_untouched() {
        let d = tmpdir("decode-pcm");
        let a = d.join("t-abc.wav");
        silent_wav(&a, 0.05, 48_000).unwrap();
        let scratch = d.join("takes");
        let got = decode_take(&a, &scratch).unwrap();
        assert_eq!(got, a, "a RIFF/WAVE take answers for itself");
        assert!(!scratch.exists(), "and no scratch was created for it");
    }

    /// The default tier stores takes as mp3; every reader below the timeline
    #[test]
    fn an_encoded_take_is_decoded_to_pcm() {
        if !ffmpeg_available() {
            return;
        }
        let d = tmpdir("decode-mp3");
        let wav = d.join("t-abc.wav");
        silent_wav(&wav, 0.10, 48_000).unwrap();
        let mp3 = d.join("t-abc.mp3");
        encode_mp3(&wav, &mp3, 96).unwrap();
        assert!(read_wav(&mp3).is_err(), "the encoded take is not PCM");

        let got = decode_take(&mp3, &d.join("takes")).unwrap();
        assert_ne!(got, mp3, "the encoded take yields a decoded copy");
        let w = read_wav(&got).unwrap();
        assert_eq!((w.channels, w.sample_rate), (1, 48_000));
        // mp3 carries encoder padding, so the length is close but not exact —
        assert!((w.seconds() - 0.10).abs() < 0.1, "{}", w.seconds());
    }

    /// A hit on the chapter's *last* line plays in silence the concat has to
    #[test]
    fn a_hit_on_the_last_line_gets_its_silence_written() {
        use crate::ambience::{plan_inject_holds, plan_inject_takes, plan_injects, InjectLayer};
        let d = tmpdir("inject-tail");
        let a = d.join("a.wav");
        let b = d.join("b.wav");
        silent_wav(&a, 1.0, 24_000).unwrap();
        silent_wav(&b, 0.9, 24_000).unwrap();

        let pool: crate::audio_pool::ClipPool = serde_json::from_value(serde_json::json!({
            "blood": {"tags": ["blood"], "files": ["injects/blood-1.mp3"], "looped": false, "dur_s": 0.5},
        }))
        .unwrap();
        let durs = std::collections::BTreeMap::from([("injects/blood-1.mp3".to_string(), 0.5)]);
        let mk = |wav: &PathBuf, injects| crate::ambience::Slot {
            wav: wav.clone(),
            scene: "s".into(),
            music: String::new(),
            speaker: "A".into(),
            injects,
            start: 0.0,
            end: 0.0,
            gap_ms: 300,
            pause_ms: 0,
            inject_ms: 0,
        };
        let mut slots = vec![
            mk(&a, Vec::new()),
            mk(
                &b,
                crate::ambience::injects_of(&[serde_json::json!({"sound": "blood"})], &pool, 2.0),
            ),
        ];
        // Lay the clock out by hand: slot 0 spans 0.0-1.0, slot 1 starts after
        slots[0].end = 1.0;
        slots[1].start = 1.3;
        slots[1].end = 2.2;

        let takes = plan_inject_takes(&slots, &pool, 1);
        plan_inject_holds(&mut slots, &takes, &durs, 1.0, 2.0);
        assert_eq!(
            slots[1].inject_ms, 500,
            "the hit's 0.5 s is the last slot's"
        );

        let o = d.join("o.wav");
        concat_slots(&slots, &o).unwrap();
        let total = read_wav(&o).unwrap().seconds();
        let events = plan_injects(&slots, &takes, &durs, &InjectLayer::default());
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(
            events[0].end <= total + 1e-6,
            "the mix is {total:.3}s and the hit ends at {:.3}s — it would be dropped",
            events[0].end
        );
    }

    /// The injection is a split sentence, and the thing that makes it one is
    #[test]
    fn a_split_sentence_is_two_wavs_and_the_effect_lands_between_them() {
        use crate::ambience::{plan_inject_holds, plan_inject_takes, plan_injects, InjectLayer};
        use std::collections::BTreeMap;
        let d = tmpdir("inject-cut");
        let seg_dir = d.join("segs");
        std::fs::create_dir_all(&seg_dir).unwrap();

        // One sentence, written as its two halves with the sound between them.
        let segments = vec![
            serde_json::json!({"speaker": "A", "text": "Hắn vung kiếm."}),
            serde_json::json!({"sound": "sword"}),
            serde_json::json!({"speaker": "A", "text": "Rồi máu văng ra."}),
        ];
        let planned = Planned::plan(&segments);
        assert_eq!(planned.speech.len(), 2, "the sound is not a line");
        assert!(
            !planned.speech.iter().any(crate::util::is_sound_item),
            "nothing the renderer could read as syntax survives into the speech"
        );

        let mut cast = crate::cast::Cast::new();
        cast.insert("A".into(), "Đức Trí".into());
        let wavs = expected_wavs(&planned, &cast, &seg_dir, true, None).unwrap();
        assert_eq!(
            wavs.len(),
            2,
            "two halves, two TTS calls, two files: {wavs:?}"
        );
        silent_wav(&wavs[0], 1.0, 48_000).unwrap();
        silent_wav(&wavs[1], 0.8, 48_000).unwrap();

        let cfg = crate::ambience::SceneMap::default();
        let pool: crate::audio_pool::ClipPool = serde_json::from_value(serde_json::json!({
            "sword": {"tags": ["sword"], "files": ["injects/sword-1.mp3"], "looped": false, "dur_s": 0.5, "mode": "hit"},
        }))
        .unwrap();
        let turns = plan_turns(&planned, &wavs, true, false, &cfg, &pool).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].injects.len(), 1, "the effect fires at the cut");
        assert!(turns[1].injects.is_empty(), "{:?}", turns[1].injects);

        let mut slots = crate::ambience::timeline(&turns, 300, &BTreeMap::new()).unwrap();
        let durs = BTreeMap::from([("injects/sword-1.mp3".to_string(), 0.5)]);
        let takes = plan_inject_takes(&slots, &pool, 7);
        plan_inject_holds(&mut slots, &takes, &durs, 1.0, 2.0);

        let o = d.join("mix.wav");
        concat_slots(&slots, &o).unwrap();
        let total = read_wav(&o).unwrap().seconds();
        let events = plan_injects(&slots, &takes, &durs, &InjectLayer::default());
        assert_eq!(events.len(), 1, "{events:?}");
        // The first half runs 0.0–1.0, so the cut is at 1.0: the effect starts
        assert!((events[0].start - 1.0).abs() < 1e-6, "{:?}", events[0]);
        assert!(
            events[0].end <= total + 1e-6,
            "the mix is {total:.3}s and the effect ends at {:.3}s — it would be dropped",
            events[0].end
        );
        // 1.0 (first half) + 0.5 (hit) + 0.3 (gap) + 0.8 (second half).
        assert!((total - 2.6).abs() < 0.01, "the mix is {total:.3}s");
    }

    #[test]
    fn a_stale_take_list_fails_by_name_instead_of_panicking() {
        // A digest that lands after the render plan was built leaves the
        // that disagreement into a worker-task panic ("index out of bounds:
        // the len is 33 but the index is 33") — a shelved chapter with no
        let segments = vec![
            serde_json::json!({"speaker": "A", "text": "1"}),
            serde_json::json!({"speaker": "B", "text": "2"}),
        ];
        let planned = Planned::plan(&segments);
        let cfg = crate::ambience::SceneMap::default();
        let pool = crate::audio_pool::ClipPool::new();
        let short = vec![PathBuf::from("only-one.wav")];
        let err = plan_turns(&planned, &short, true, false, &cfg, &pool).unwrap_err();
        assert!(
            err.to_string()
                .contains("timeline has 2 turns for 1 rendered segments"),
            "{err:#}"
        );
    }

    #[test]
    fn a_cross_device_publish_copies_through_an_incoming_name() {
        let d = tmpdir("place-copy");
        let from = d.join("ch01.mp3");
        std::fs::write(&from, "new audio").unwrap();
        let to = d.join("Ch.1 - Một.mp3");
        std::fs::write(&to, "old audio").unwrap();

        copy_into(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new audio");
        assert!(!from.exists(), "the source goes once the copy lands");
        assert!(
            !d.join("Ch.1 - Một.mp3.incoming").exists(),
            "no partial is left behind"
        );
    }
}
