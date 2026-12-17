use super::mix::slot_effect;
use super::*;

pub(crate) fn ffmpeg(args: &[String]) -> Result<()> {
    let out = Command::new("ffmpeg")
        .args(args)
        .output()
        .context("spawning ffmpeg")?;
    if !out.status.success() {
        anyhow::bail!(
            "ffmpeg failed: {}",
            crate::util::head_chars(&String::from_utf8_lossy(&out.stderr), 300)
        );
    }
    Ok(())
}

pub(crate) fn s(v: impl ToString) -> String {
    v.to_string()
}

/// The edge fade every spoken slot gets: a line must not begin or end on a hard
pub const FADE_S: f64 = 0.1;

const VOICE_FRAME_S: f64 = 0.02;
const VOICE_GATE_DB: f64 = -45.0;
const PEAK_CEILING: f64 = 0.98;

/// `sox`, the second audio engine the merge shells out to. A voice treatment
fn sox(args: &[String]) -> Result<()> {
    let out = Command::new("sox")
        .args(args)
        .output()
        .context("spawning sox")?;
    if !out.status.success() {
        anyhow::bail!(
            "sox failed: {}",
            crate::util::head_chars(&String::from_utf8_lossy(&out.stderr), 300)
        );
    }
    Ok(())
}

/// The longest decay any span in this chapter asks for. Zero when nothing
pub(crate) fn voice_reserve(spans: &[Span], presets: &BTreeMap<String, VoiceFx>) -> f64 {
    spans
        .iter()
        .filter_map(|s| s.reverb.as_ref())
        .filter_map(|r| presets.get(r))
        .map(VoiceFx::tail_s)
        .fold(0.0_f64, f64::max)
}

/// Pad `raw` out to `span_len` and put a [`FADE_S`] fade at each edge. Used for
fn fade_edges(raw: &Path, out: &Path, span_len: f64) -> Result<()> {
    let af = format!(
        "apad=whole_dur={span_len:.3},atrim=0:{span_len:.3},\
         afade=t=in:st=0:d={FADE_S:.3},afade=t=out:st={:.3}:d={FADE_S:.3}",
        (span_len - FADE_S).max(0.0)
    );
    ffmpeg(&[
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        s(raw.display()),
        "-ar".into(),
        "48000".into(),
        "-ac".into(),
        "1".into(),
        "-af".into(),
        af,
        "-c:a".into(),
        "pcm_s16le".into(),
        s(out.display()),
    ])
}

fn speech_level(wav: &crate::assemble::Wav) -> Option<(f64, f64)> {
    if wav.bits != 16 || wav.data.len() < 2 {
        return None;
    }
    let channels = wav.channels.max(1) as usize;
    let frame_bytes = channels * 2;
    let frames = wav.data.len() / frame_bytes;
    if frames == 0 {
        return None;
    }
    let block_frames = ((wav.sample_rate as f64 * VOICE_FRAME_S).round() as usize).max(1);
    let gate = 10f64.powf(VOICE_GATE_DB / 20.0);
    let gate_power = gate * gate;
    let mut peak = 0f64;
    let mut active_energy = 0f64;
    let mut active_samples = 0usize;
    let mut start = 0usize;
    while start < frames {
        let end = (start + block_frames).min(frames);
        let mut energy = 0f64;
        let mut samples = 0usize;
        for frame in start..end {
            let offset = frame * frame_bytes;
            for channel in 0..channels {
                let at = offset + channel * 2;
                let sample = i16::from_le_bytes([wav.data[at], wav.data[at + 1]]) as f64 / 32768.0;
                peak = peak.max(sample.abs());
                energy += sample * sample;
                samples += 1;
            }
        }
        if energy / samples as f64 >= gate_power {
            active_energy += energy;
            active_samples += samples;
        }
        start = end;
    }
    if active_samples == 0 || active_energy <= 0.0 {
        return None;
    }
    let rms = (active_energy / active_samples as f64).sqrt();
    Some((20.0 * rms.log10(), peak))
}

pub(crate) fn range_gain_db(level_db: f64, peak: f64, range: &VoiceRange) -> f64 {
    let (lo, hi) = range.bounds();
    let wanted = if level_db < lo {
        lo - level_db
    } else if level_db > hi {
        hi - level_db
    } else {
        return 0.0;
    };
    if wanted <= 0.0 {
        return wanted;
    }
    if peak <= 0.0 {
        return 0.0;
    }
    let headroom = 20.0 * (PEAK_CEILING / peak).log10();
    wanted.min(headroom.max(0.0))
}

pub(crate) fn voice_gain_db(path: &Path, range: &VoiceRange) -> Result<f64> {
    let wav = crate::assemble::read_wav(path)?;
    let Some((level_db, peak)) = speech_level(&wav) else {
        return Ok(0.0);
    };
    Ok(range_gain_db(level_db, peak, range))
}

/// The whole voice track: every slot's piece treated and placed at its own
pub(crate) fn build_voice_track(
    voice_wav: &Path,
    slots: &[Slot],
    spans: &[Span],
    presets: &BTreeMap<String, VoiceFx>,
    range: &VoiceRange,
    total: f64,
    work: &Path,
) -> Result<PathBuf> {
    let pieces: Vec<(PathBuf, f64, f64)> = crate::util::parallel_map(slots, |n, slot| {
        let len = (slot.end - slot.start).max(0.0);
        if len <= 0.0 {
            return Ok(None);
        }
        // Seek BEFORE the input: `-ss` as an input option seeks (PCM is
        let raw = work.join(format!("v{n}.raw.wav"));
        ffmpeg(&[
            "-y".into(),
            "-loglevel".into(),
            "error".into(),
            "-ss".into(),
            format!("{:.3}", slot.start),
            "-t".into(),
            format!("{len:.3}"),
            "-i".into(),
            s(voice_wav.display()),
            "-ar".into(),
            "48000".into(),
            "-ac".into(),
            "1".into(),
            "-c:a".into(),
            "pcm_s16le".into(),
            s(raw.display()),
        ])?;
        let fx = slot_effect(slot, spans, presets);
        let tail = fx.map(|(f, _)| f.tail_s()).unwrap_or(0.0);
        let span_len = len + tail;
        let p = work.join(format!("v{n}.wav"));
        match fx {
            Some((f, narrator)) => {
                let depth = if narrator { NARRATOR_DEPTH } else { 1.0 };
                apply_voice_fx(f, depth, &raw, &p, span_len, work)?;
            }
            None => fade_edges(&raw, &p, span_len)?,
        }
        let gain_db = voice_gain_db(&p, range)?;
        Ok(Some((p, slot.start, gain_db)))
    })?
    .into_iter()
    .flatten()
    .collect();
    let voice_fx = work.join("voice_fx.wav");
    place_voice(&pieces, &voice_fx, total)?;
    Ok(voice_fx)
}

/// Run one slot's treatment: the effect, the reserved tail, the edge fades, and
fn apply_voice_fx(
    fx: &VoiceFx,
    depth: f64,
    raw: &Path,
    out: &Path,
    span_len: f64,
    work: &Path,
) -> Result<()> {
    if depth <= 0.0 {
        return fade_edges(raw, out, span_len);
    }
    let stem = out
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("v")
        .to_string();
    let (engine, chain) = fx.engine_and_chain();
    let chain = chain.trim();
    let processed = work.join(format!("{stem}.wet.wav"));
    match engine {
        FxEngine::Ffmpeg => {
            let mut af: Vec<String> = Vec::new();
            if !chain.is_empty() {
                af.push(chain.to_string());
            }
            af.push(format!("apad=whole_dur={span_len:.3}"));
            af.push(format!("atrim=0:{span_len:.3}"));
            af.push(format!("afade=t=in:st=0:d={FADE_S:.3}"));
            af.push(format!(
                "afade=t=out:st={:.3}:d={FADE_S:.3}",
                (span_len - FADE_S).max(0.0)
            ));
            ffmpeg(&[
                "-y".into(),
                "-loglevel".into(),
                "error".into(),
                "-i".into(),
                s(raw.display()),
                "-ar".into(),
                "48000".into(),
                "-ac".into(),
                "1".into(),
                "-af".into(),
                af.join(","),
                "-c:a".into(),
                "pcm_s16le".into(),
                s(processed.display()),
            ])?;
        }
        FxEngine::Sox => {
            // SoX's `reverb` never extends its own output, so the room has to
            let padded = work.join(format!("{stem}.pad.wav"));
            ffmpeg(&[
                "-y".into(),
                "-loglevel".into(),
                "error".into(),
                "-i".into(),
                s(raw.display()),
                "-ar".into(),
                "48000".into(),
                "-ac".into(),
                "1".into(),
                "-af".into(),
                format!("apad=whole_dur={span_len:.3}"),
                "-c:a".into(),
                "pcm_s16le".into(),
                s(padded.display()),
            ])?;
            let wet = work.join(format!("{stem}.sox.wav"));
            if chain.is_empty() {
                std::fs::copy(&padded, &wet)?;
            } else {
                let mut args = vec!["-q".to_string(), s(padded.display()), s(wet.display())];
                args.extend(chain.split_whitespace().map(str::to_string));
                sox(&args)?;
            }
            let af = format!(
                "atrim=0:{span_len:.3},afade=t=in:st=0:d={FADE_S:.3},\
                 afade=t=out:st={:.3}:d={FADE_S:.3}",
                (span_len - FADE_S).max(0.0)
            );
            ffmpeg(&[
                "-y".into(),
                "-loglevel".into(),
                "error".into(),
                "-i".into(),
                s(wet.display()),
                "-ar".into(),
                "48000".into(),
                "-ac".into(),
                "1".into(),
                "-af".into(),
                af,
                "-c:a".into(),
                "pcm_s16le".into(),
                s(processed.display()),
            ])?;
        }
    }
    if depth >= 1.0 {
        std::fs::rename(&processed, out)?;
        return Ok(());
    }
    // The dry leg is the un-treated piece: it is mixed back in for the
    let dry_len = (span_len - fx.tail_s()).max(0.0);
    let dry_fade_out = (dry_len - FADE_S).max(0.0);
    ffmpeg(&[
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        s(raw.display()),
        "-i".into(),
        s(processed.display()),
        "-filter_complex".into(),
        format!(
            "[0:a]afade=t=in:st=0:d={FADE_S:.3},\
             afade=t=out:st={dry_fade_out:.3}:d={FADE_S:.3},\
             volume={:.4}[d];[1:a]volume={depth:.4}[w];\
             [d][w]amix=inputs=2:normalize=0,atrim=0:{span_len:.3}[m]",
            1.0 - depth
        ),
        "-map".into(),
        "[m]".into(),
        "-ar".into(),
        "48000".into(),
        "-ac".into(),
        "1".into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        s(out.display()),
    ])
}

/// Sum the slot pieces at their absolute offsets, then pad the whole track out
fn place_voice(pieces: &[(PathBuf, f64, f64)], out: &Path, total: f64) -> Result<()> {
    if pieces.is_empty() {
        return ffmpeg(&[
            "-y".into(),
            "-loglevel".into(),
            "error".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "anullsrc=r=48000:cl=mono".into(),
            "-t".into(),
            format!("{total:.3}"),
            "-c:a".into(),
            "pcm_s16le".into(),
            s(out.display()),
        ]);
    }
    let mut args: Vec<String> = vec!["-y".into(), "-loglevel".into(), "error".into()];
    for (p, _, _) in pieces {
        args.push("-i".into());
        args.push(s(p.display()));
    }
    let mut graph = String::new();
    for (i, (_, start, gain_db)) in pieces.iter().enumerate() {
        let ms = (start * 1000.0).round().max(0.0) as i64;
        let trim = if gain_db.abs() < 1e-6 {
            String::new()
        } else {
            let gain = 10f64.powf(gain_db / 20.0);
            format!("volume={gain:.6},")
        };
        graph.push_str(&format!("[{i}:a]{trim}adelay={ms}[p{i}];"));
    }
    let labels: String = (0..pieces.len()).map(|i| format!("[p{i}]")).collect();
    if pieces.len() == 1 {
        graph.push_str(&format!(
            "{labels}apad=whole_dur={total:.3},atrim=0:{total:.3}[v]"
        ));
    } else {
        graph.push_str(&format!(
            "{labels}amix=inputs={}:normalize=0,apad=whole_dur={total:.3},atrim=0:{total:.3}[v]",
            pieces.len()
        ));
    }
    args.push("-filter_complex".into());
    args.push(graph);
    args.push("-map".into());
    args.push("[v]".into());
    args.push("-ar".into());
    args.push("48000".into());
    args.push("-ac".into());
    args.push("1".into());
    args.push("-c:a".into());
    args.push("pcm_s16le".into());
    args.push(s(out.display()));
    ffmpeg(&args)
}
