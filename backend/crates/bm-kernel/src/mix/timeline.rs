use super::*;

#[derive(Debug, Clone)]
pub(crate) struct Speech {
    pub start: f64,
    pub end: f64,
    pub take: Take,
}

#[derive(Debug, Clone)]
pub(crate) struct PlacedCue {
    pub at: f64,
    pub end: f64,
    /// Where the slice stops: a music run that crossfades runs past its end.
    pub play_end: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    /// For a hit: seconds to the next speech start, where its gain drops.
    pub tail_from: Option<f64>,
    pub cue: Cue,
    pub take: SoundTake,
}

#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub chapter: ChapterId,
    pub speech: Vec<Speech>,
    pub cues: Vec<PlacedCue>,
    /// Pause intervals on the delivered clock: where music lifts.
    pub beats: Vec<(f64, f64)>,
    pub title_end: Option<f64>,
    pub total: f64,
}

pub(crate) fn plan(
    script: &Script,
    takes: &[Take],
    sound_takes: &[SoundTake],
    mix: &MixSettings,
) -> Result<Plan, MixError> {
    let chapter = script.chapter;
    let title_present = takes
        .first()
        .is_some_and(|take| take.id == (TakeId::Title { chapter }));
    let mut expected = Vec::new();
    if title_present {
        expected.push(TakeId::Title { chapter });
    }
    for line in &script.lines {
        expected.push(TakeId::Line {
            chapter,
            line: line.id,
        });
    }
    if takes.len() != expected.len() {
        return Err(MixError::failed(
            "bad_input",
            format!(
                "merge.mix has {} speech takes, expected {}",
                takes.len(),
                expected.len()
            ),
        ));
    }
    for (take, id) in takes.iter().zip(&expected) {
        if take.id != *id {
            return Err(MixError::failed(
                "bad_input",
                format!("speech take {} is out of order, expected {id}", take.id),
            ));
        }
        if !take.duration.is_finite() || take.duration <= 0.0 {
            return Err(MixError::failed(
                "bad_input",
                format!("take {} has no duration", take.id),
            ));
        }
    }
    if sound_takes.len() != script.cues.len() {
        return Err(MixError::failed(
            "bad_input",
            format!(
                "merge.mix has {} sound takes for {} cues",
                sound_takes.len(),
                script.cues.len()
            ),
        ));
    }
    for (at, take) in sound_takes.iter().enumerate() {
        let want = TakeId::Sound {
            chapter,
            cue: at as u32 + 1,
        };
        if take.take.id != want {
            return Err(MixError::failed(
                "bad_input",
                format!("sound take {} is not {want}", take.take.id),
            ));
        }
        if !take.take.duration.is_finite() || take.take.duration <= 0.0 {
            return Err(MixError::failed(
                "bad_input",
                format!("sound take {want} has no duration"),
            ));
        }
    }
    // Beats: the strongest declared pause before a line, up to the cap.
    let title_offset = usize::from(title_present);
    let line_pos: BTreeMap<LineId, usize> = script
        .lines
        .iter()
        .enumerate()
        .map(|(i, line)| (line.id, i + title_offset))
        .collect();
    let mut beat_for: BTreeMap<usize, f64> = BTreeMap::new();
    for cue in &script.cues {
        let Anchor::Before { line } = cue.anchor else {
            continue;
        };
        let Some(&idx) = line_pos.get(&line) else {
            continue;
        };
        if idx == 0 {
            continue;
        }
        let pause = mix.pauses.before.of(cue.kind);
        if pause > 0.0 && pause > beat_for.get(&idx).copied().unwrap_or(0.0) {
            beat_for.insert(idx, pause);
        }
    }
    let mut candidates: Vec<(f64, usize)> = beat_for.into_iter().map(|(i, p)| (p, i)).collect();
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let beats_by_item: BTreeMap<usize, f64> = candidates
        .into_iter()
        .take(mix.pauses.max_beats_per_chapter)
        .map(|(pause, idx)| (idx, pause))
        .collect();

    // Pre-tempo layout, then the delivered clock.
    let mut t = 0.0f64;
    let mut speech = Vec::with_capacity(takes.len());
    let mut beat_pre: Vec<(f64, f64)> = Vec::new();
    for (i, take) in takes.iter().enumerate() {
        if i > 0 {
            let beat = beats_by_item.get(&i).copied().unwrap_or(0.0);
            if beat > 0.0 {
                let silence = t;
                t += mix.pauses.line_gap_s + beat;
                beat_pre.push((silence, t));
            } else {
                t += mix.pauses.line_gap_s;
            }
        }
        let start = t;
        t += take.duration;
        speech.push(Speech {
            start,
            end: t,
            take: take.clone(),
        });
    }
    let speed = mix.speed;
    let scale = |x: f64| x / speed;
    for item in &mut speech {
        item.start = scale(item.start);
        item.end = scale(item.end);
    }
    let speech_end = scale(t);
    let title_end = title_present.then(|| speech[0].end);
    let beats: Vec<(f64, f64)> = beat_pre
        .iter()
        .map(|(a, b)| (scale(*a), scale(*b)))
        .collect();

    let at_of = |anchor: Anchor| -> f64 {
        match anchor {
            Anchor::Start => 0.0,
            Anchor::End => speech_end,
            Anchor::Before { line } => match line_pos.get(&line) {
                Some(&idx) if idx > 0 => speech[idx - 1].end,
                _ => 0.0,
            },
        }
    };
    let ats: Vec<f64> = script.cues.iter().map(|cue| at_of(cue.anchor)).collect();
    let mut cues: Vec<PlacedCue> = Vec::with_capacity(script.cues.len());
    for (i, cue) in script.cues.iter().enumerate() {
        let take = sound_takes[i].clone();
        let at = ats[i];
        let clip = take.take.duration;
        let hold = take.hold.filter(|h| h.is_finite() && *h > 0.0);
        let stopped_by_hold = hold.is_some_and(|h| h < clip);
        let natural = hold.map_or(clip, |h| h.min(clip));
        let fade_in = match cue.kind {
            CueKind::Bed => mix.fades.bed_in_s,
            CueKind::Music => mix.fades.music_in_s,
            CueKind::Hit => mix.fades.hit_s,
        };
        let mut fade_out = match cue.kind {
            CueKind::Bed => mix.fades.bed_out_s,
            CueKind::Music => mix.fades.music_out_s,
            CueKind::Hit => {
                if stopped_by_hold {
                    mix.fades.hit_stop_s
                } else {
                    mix.fades.hit_tail_s
                }
            }
        };
        let end = match cue.kind {
            CueKind::Hit => at + natural,
            CueKind::Bed | CueKind::Music => {
                if let Some(h) = hold {
                    at + h
                } else {
                    let next = script
                        .cues
                        .iter()
                        .enumerate()
                        .skip(i + 1)
                        .filter(|(j, other)| other.kind == cue.kind && ats[*j] > at + 1e-9)
                        .map(|(j, _)| ats[j])
                        .fold(f64::INFINITY, f64::min);
                    if next.is_finite() {
                        next
                    } else {
                        let tail = if cue.kind == CueKind::Bed {
                            fade_out = mix.fades.bed_end_s;
                            mix.fades.bed_end_s
                        } else {
                            mix.fades.music_out_s
                        };
                        at.max(speech_end) + tail
                    }
                }
            }
        };
        cues.push(PlacedCue {
            at,
            end,
            play_end: end,
            fade_in,
            fade_out,
            tail_from: None,
            cue: cue.clone(),
            take,
        });
    }
    // Music runs that meet crossfade: the earlier one runs past the next
    // run's start by the crossfade.
    let music: Vec<usize> = cues
        .iter()
        .enumerate()
        .filter(|(_, cue)| cue.cue.kind == CueKind::Music)
        .map(|(i, _)| i)
        .collect();
    let xfade = mix.fades.music_xfade_s;
    let slack = xfade + 1.0;
    for (pos, &i) in music.iter().enumerate() {
        let mut adjacent_prev = false;
        if let Some(prev) = pos.checked_sub(1).map(|p| music[p]) {
            let gap = cues[i].at - cues[prev].end;
            if gap >= -1e-9 && gap <= slack {
                adjacent_prev = true;
                let extended = cues[i].at + xfade;
                if extended > cues[prev].play_end {
                    cues[prev].play_end = extended;
                }
                cues[prev].fade_out = xfade;
            }
        }
        cues[i].fade_in = if adjacent_prev {
            xfade
        } else {
            mix.fades.music_in_s
        };
        let adjacent_next = music.get(pos + 1).is_some_and(|next| {
            let gap = cues[*next].at - cues[i].end;
            gap >= -1e-9 && gap <= slack
        });
        cues[i].fade_out = if adjacent_next {
            xfade
        } else {
            mix.fades.music_out_s
        };
    }
    let mut total = speech_end;
    for cue in &cues {
        total = total.max(cue.end).max(cue.play_end);
    }
    if total <= 0.0 {
        total = 0.1;
    }
    // A hit that runs under the following speech drops to tail_gain there.
    if (mix.tail_gain - 1.0).abs() > 1e-9 {
        for cue in &mut cues {
            if cue.cue.kind != CueKind::Hit {
                continue;
            }
            if let Some(next) = speech.iter().find(|item| item.start >= cue.at - 1e-9) {
                let cut = next.start - cue.at;
                if cut < cue.end - cue.at - 1e-9 {
                    cue.tail_from = Some(cut.max(0.0));
                }
            }
        }
    }
    Ok(Plan {
        chapter,
        speech,
        cues,
        beats,
        title_end,
        total,
    })
}

pub(crate) fn cue_sheet(plan: &Plan) -> CueSheet {
    let mut cues: Vec<TimedCue> = plan
        .cues
        .iter()
        .map(|cue| TimedCue {
            at: cue.at,
            cue: cue.cue.clone(),
        })
        .collect();
    cues.sort_by(|a, b| a.at.total_cmp(&b.at));
    CueSheet {
        chapter: plan.chapter,
        cues,
    }
}
