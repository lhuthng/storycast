//! Declarative timeline resolver: beats, `Take.marks` anchors, adjacent music
//! crossfades, live playback controls, and WebVTT/SRT subtitle export.

use std::collections::HashMap;

use crate::format::{AnchorEdge, PoolKind, Score, ScoreAnchor, TrackKind};

pub const TRACK_MASK_BED: u8 = 1 << 0;
pub const TRACK_MASK_MUSIC: u8 = 1 << 1;
pub const TRACK_MASK_HIT: u8 = 1 << 2;

/// Live playback overrides applied by `Score::resolve` in <1 ms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackControls {
    pub pause_scale: f32,
    pub sfx_enabled: bool,
    pub ambience_gain_db: f32,
    pub music_gain_db: f32,
    pub muted_tracks: u8,
}

impl Default for PlaybackControls {
    fn default() -> Self {
        Self {
            pause_scale: 1.0,
            sfx_enabled: true,
            ambience_gain_db: 0.0,
            music_gain_db: 0.0,
            muted_tracks: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSpeech {
    pub line_id: u32,
    pub asset: u16,
    pub start_s: f64,
    pub dur_s: f64,
    pub fade_in_s: f64,
    pub fade_out_s: f64,
    pub speed: f64,
    pub gain_linear: f64,
    pub fx_sox: Option<u16>,
    pub fx_ffmpeg: Option<u16>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCue {
    pub track: TrackKind,
    pub asset: u16,
    pub cue_index: u32,
    pub start_s: f64,
    pub end_s: f64,
    pub play_end_s: f64,
    pub fade_in_s: f64,
    pub fade_out_s: f64,
    pub looped: bool,
    pub loop_xfade_s: f64,
    pub base_gain: f64,
    pub tail_from_s: Option<f64>,
    pub tail_gain: f64,
    pub pauses: Vec<(f64, f64)>,
    pub pause_gain: f64,
    pub ramp_s: f64,
    pub oneshot_out_s: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSubtitle {
    pub line_id: u32,
    pub start_s: f64,
    pub end_s: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTimeline {
    pub sample_rate: u32,
    pub total_s: f64,
    pub title_end_s: Option<f64>,
    pub speech: Vec<ResolvedSpeech>,
    pub cues: Vec<ResolvedCue>,
    pub subtitles: Vec<ResolvedSubtitle>,
}

impl Score {
    /// Resolves structural lines, beats, `Take.marks` anchors, and adjacent music
    /// crossfades into an exact timeline under `controls`.
    pub fn resolve(&self, controls: &PlaybackControls) -> ResolvedTimeline {
        let speed = if self.meta.global_speed.is_finite() && self.meta.global_speed > 0.0 {
            self.meta.global_speed as f64
        } else {
            1.0
        };
        let pause_scale = if controls.pause_scale.is_finite() && controls.pause_scale >= 0.0 {
            controls.pause_scale as f64
        } else {
            1.0
        };

        let line_idx_by_id: HashMap<u32, usize> = self
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| (l.id, i))
            .collect();

        // 1. Select up to `max_beats` longest cue pauses at line ends (matches mix.lua:467-496).
        let mut beat_for: HashMap<usize, f64> = HashMap::new();
        for cue in &self.accompaniment {
            if cue.beat_pause_ms == 0 {
                continue;
            }
            if let ScoreAnchor::LineEdge {
                line_id,
                edge: AnchorEdge::End,
                ..
            } = cue.start_anchor
            {
                if let Some(&idx) = line_idx_by_id.get(&line_id) {
                    if idx + 1 < self.lines.len() {
                        let pause_s = (cue.beat_pause_ms as f64 / 1000.0) * pause_scale;
                        let entry = beat_for.entry(idx + 1).or_insert(0.0);
                        if pause_s > *entry {
                            *entry = pause_s;
                        }
                    }
                }
            }
        }
        let mut candidates: Vec<(f64, usize)> =
            beat_for.into_iter().map(|(idx, p)| (p, idx)).collect();
        candidates.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        let mut beats_by_item: HashMap<usize, f64> = HashMap::new();
        for (pause_s, idx) in candidates.into_iter().take(self.meta.max_beats as usize) {
            beats_by_item.insert(idx, pause_s);
        }

        // 2. Lay out speech lines sequentially, scaling spoken span by `speed` (tail_ms unscaled).
        let mut t = 0.0_f64;
        let mut speech_spans: Vec<(f64, f64)> = Vec::with_capacity(self.lines.len());
        let mut beats_scaled: Vec<(f64, f64)> = Vec::new();
        let mut speech = Vec::with_capacity(self.lines.len());

        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                let base_gap_s =
                    (line.gap_ms.unwrap_or(self.meta.line_gap_ms) as f64 / 1000.0) * pause_scale;
                let beat_s = beats_by_item.get(&i).copied().unwrap_or(0.0);
                if beat_s > 0.0 {
                    let silence = t;
                    t += base_gap_s + beat_s;
                    beats_scaled.push((silence / speed, t / speed));
                } else {
                    t += base_gap_s;
                }
            }
            let start_unscaled = t;
            let raw_dur_s = line.duration_ms as f64 / 1000.0;
            t += raw_dur_s;
            let start_s = start_unscaled / speed;
            let end_s = t / speed;
            speech_spans.push((start_s, end_s));
            let dur_s = (end_s - start_s) + (line.tail_ms as f64 / 1000.0);
            speech.push(ResolvedSpeech {
                line_id: line.id,
                asset: line.asset,
                start_s,
                dur_s,
                fade_in_s: line.fade_in_ms as f64 / 1000.0,
                fade_out_s: line.fade_out_ms as f64 / 1000.0,
                speed,
                gain_linear: cb_to_linear(line.gain_cb),
                fx_sox: line.fx_sox,
                fx_ffmpeg: line.fx_ffmpeg,
            });
        }

        let speech_end = t / speed;
        let title_end_s = self
            .meta
            .title_take
            .and_then(|idx| speech_spans.get(idx as usize))
            .map(|&(_, end)| end);

        // 3. Resolve cue anchors (including Take.marks for mid-line cues).
        let resolve_anchor = |anchor: &ScoreAnchor| -> f64 {
            match *anchor {
                ScoreAnchor::ChapterStart { offset_ms } => (offset_ms as f64 / 1000.0).max(0.0),
                ScoreAnchor::ChapterEnd { offset_ms } => {
                    (speech_end + offset_ms as f64 / 1000.0).max(0.0)
                }
                ScoreAnchor::LineEdge {
                    line_id,
                    edge,
                    offset_ms,
                } => {
                    let base = line_idx_by_id
                        .get(&line_id)
                        .and_then(|&i| speech_spans.get(i))
                        .map(|&(s, e)| match edge {
                            AnchorEdge::Start => s,
                            AnchorEdge::End => e,
                        })
                        .unwrap_or(speech_end);
                    (base + offset_ms as f64 / 1000.0).max(0.0)
                }
                ScoreAnchor::LineMark {
                    line_id,
                    cue_index,
                    offset_ms,
                } => {
                    let Some(&i) = line_idx_by_id.get(&line_id) else {
                        return speech_end;
                    };
                    let (start_s, end_s) = speech_spans[i];
                    let mark_s = self
                        .pool
                        .get(self.lines[i].asset as usize)
                        .and_then(|asset| match &asset.kind {
                            PoolKind::Speech { marks, .. } => marks
                                .iter()
                                .find(|&&(idx, _)| idx == cue_index)
                                .map(|&(_, ms)| ms as f64 / 1000.0),
                            PoolKind::Sound { .. } => None,
                        });
                    let base = match mark_s {
                        Some(m) => (start_s + m / speed).clamp(start_s, end_s),
                        None => start_s,
                    };
                    (base + offset_ms as f64 / 1000.0).max(0.0)
                }
            }
        };

        let ats: Vec<f64> = self
            .accompaniment
            .iter()
            .map(|c| resolve_anchor(&c.start_anchor))
            .collect();

        let fades = &self.meta.fades;
        let mut cues: Vec<ResolvedCue> = Vec::with_capacity(self.accompaniment.len());

        for (i, cue) in self.accompaniment.iter().enumerate() {
            let at = ats[i];
            let clip_s = self
                .pool
                .get(cue.asset as usize)
                .map(|a| a.duration_ms as f64 / 1000.0)
                .unwrap_or(0.0);
            let hold_s = cue.hold_ms.filter(|&m| m > 0).map(|m| m as f64 / 1000.0);
            let stopped_by_hold = hold_s.is_some_and(|h| h < clip_s);
            let natural_s = hold_s.map_or(clip_s, |h| h.min(clip_s));

            let default_in = match cue.track {
                TrackKind::Bed => fades.bed_in_ms,
                TrackKind::Music => fades.music_in_ms,
                TrackKind::Hit => fades.hit_ms,
            } as f64
                / 1000.0;
            let mut fade_out_s = cue.fade_out_ms.map(|m| m as f64 / 1000.0).unwrap_or_else(|| {
                (match cue.track {
                    TrackKind::Bed => fades.bed_out_ms,
                    TrackKind::Music => fades.music_out_ms,
                    TrackKind::Hit if stopped_by_hold => fades.hit_stop_ms,
                    TrackKind::Hit => fades.hit_tail_ms,
                }) as f64
                    / 1000.0
            });
            let fade_in_s = cue
                .fade_in_ms
                .map(|m| m as f64 / 1000.0)
                .unwrap_or(default_in);

            let finish = if let Some(ref end_a) = cue.end_anchor {
                resolve_anchor(end_a).max(at)
            } else if cue.track == TrackKind::Hit {
                at + natural_s
            } else if let Some(h) = hold_s {
                at + h
            } else {
                let next_at = self
                    .accompaniment
                    .iter()
                    .enumerate()
                    .skip(i + 1)
                    .filter(|&(j, other)| other.track == cue.track && ats[j] > at + 1e-9)
                    .map(|(j, _)| ats[j])
                    .reduce(f64::min);
                match next_at {
                    Some(n) => n,
                    None => {
                        let tail = match cue.track {
                            TrackKind::Bed => {
                                fade_out_s = fades.bed_end_ms as f64 / 1000.0;
                                fades.bed_end_ms as f64 / 1000.0
                            }
                            TrackKind::Music => fades.music_out_ms as f64 / 1000.0,
                            TrackKind::Hit => 0.0,
                        };
                        at.max(speech_end) + tail
                    }
                }
            };

            let muted = match cue.track {
                TrackKind::Bed => !controls.sfx_enabled || (controls.muted_tracks & TRACK_MASK_BED) != 0,
                TrackKind::Music => (controls.muted_tracks & TRACK_MASK_MUSIC) != 0,
                TrackKind::Hit => !controls.sfx_enabled || (controls.muted_tracks & TRACK_MASK_HIT) != 0,
            };
            let track_trim_db = match cue.track {
                TrackKind::Bed => controls.ambience_gain_db as f64,
                TrackKind::Music => controls.music_gain_db as f64,
                TrackKind::Hit => 0.0,
            };
            let base_gain = if muted {
                0.0
            } else {
                cb_to_linear(cue.base_gain_cb) * db_to_linear(track_trim_db)
            };

            cues.push(ResolvedCue {
                track: cue.track,
                asset: cue.asset,
                cue_index: cue.cue_index,
                start_s: at,
                end_s: finish,
                play_end_s: finish,
                fade_in_s,
                fade_out_s,
                looped: cue.looped,
                loop_xfade_s: cue.loop_xfade_ms as f64 / 1000.0,
                base_gain,
                tail_from_s: None,
                tail_gain: cb_to_linear(cue.tail_gain_cb),
                pauses: beats_scaled.clone(),
                pause_gain: cb_to_linear(cue.pause_gain_cb),
                ramp_s: cue.ramp_ms as f64 / 1000.0,
                oneshot_out_s: cue.oneshot_out_ms as f64 / 1000.0,
            });
        }

        // 4. Adjacent music crossfade extension (matches mix.lua:626-665).
        let music_indices: Vec<usize> = cues
            .iter()
            .enumerate()
            .filter(|(_, c)| c.track == TrackKind::Music)
            .map(|(i, _)| i)
            .collect();
        let xfade = fades.music_xfade_ms as f64 / 1000.0;
        let slack = xfade + 1.0;
        for pos in 0..music_indices.len() {
            let cur = music_indices[pos];
            let mut adjacent_prev = false;
            if pos > 0 {
                let prev = music_indices[pos - 1];
                let gap = cues[cur].start_s - cues[prev].end_s;
                if gap >= -1e-9 && gap <= slack {
                    adjacent_prev = true;
                    let extended = cues[cur].start_s + xfade;
                    if extended > cues[prev].play_end_s {
                        cues[prev].play_end_s = extended;
                    }
                    cues[prev].fade_out_s = xfade;
                }
            }
            cues[cur].fade_in_s = if adjacent_prev {
                xfade
            } else {
                fades.music_in_ms as f64 / 1000.0
            };
            let adjacent_next = pos + 1 < music_indices.len() && {
                let next = music_indices[pos + 1];
                let gap = cues[next].start_s - cues[cur].end_s;
                gap >= -1e-9 && gap <= slack
            };
            cues[cur].fade_out_s = if adjacent_next {
                xfade
            } else {
                fades.music_out_ms as f64 / 1000.0
            };
        }

        // 5. Hit tail_from when next speech starts while hit is still decaying.
        let global_tail_gain = cb_to_linear(self.meta.tail_gain_cb);
        if (global_tail_gain - 1.0).abs() > 1e-9 {
            for cue in &mut cues {
                if cue.track == TrackKind::Hit {
                    for item in &speech {
                        if item.start_s > cue.start_s + 0.05 - 1e-9 {
                            let cut = item.start_s - cue.start_s;
                            if cut < (cue.end_s - cue.start_s) - 1e-9 {
                                cue.tail_from_s = Some(cut.max(0.0));
                            }
                            break;
                        }
                    }
                }
            }
        }

        let mut total_s = speech_end;
        for cue in &cues {
            total_s = total_s.max(cue.end_s).max(cue.play_end_s);
        }
        if total_s <= 0.0 {
            total_s = 0.1;
        }

        // 6. Subtitles from TEXT chunk aligned to resolved speech spans.
        let text_by_id: HashMap<u32, &str> = self
            .text
            .iter()
            .map(|t| (t.line_id, t.text.as_str()))
            .collect();
        let subtitles = speech
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let text = text_by_id.get(&s.line_id)?;
                let (start_s, end_s) = speech_spans[i];
                Some(ResolvedSubtitle {
                    line_id: s.line_id,
                    start_s,
                    end_s,
                    text: (*text).to_owned(),
                })
            })
            .collect();

        ResolvedTimeline {
            sample_rate: self.meta.sample_rate,
            total_s,
            title_end_s,
            speech,
            cues,
            subtitles,
        }
    }

    /// Returns deduplicated `POOL` indices whose speech or cue spans overlap
    /// `[start_ms, end_ms]` under `controls` (used for lazy prefetch & seek).
    pub fn assets_in_window(
        &self,
        start_ms: u32,
        end_ms: u32,
        controls: &PlaybackControls,
    ) -> Vec<u16> {
        let tl = self.resolve(controls);
        let lo = start_ms as f64 / 1000.0;
        let hi = (end_ms.max(start_ms)) as f64 / 1000.0;
        let mut out = Vec::new();
        for s in &tl.speech {
            if s.start_s + s.dur_s >= lo && s.start_s <= hi {
                out.push(s.asset);
            }
        }
        for c in &tl.cues {
            if c.base_gain > 0.0 && c.play_end_s >= lo && c.start_s <= hi {
                out.push(c.asset);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

impl ResolvedTimeline {
    pub fn to_webvtt(&self) -> String {
        let mut out = String::from("WEBVTT\n\n");
        for sub in &self.subtitles {
            out.push_str(&format!(
                "{} --> {}\n{}\n\n",
                fmt_ts(sub.start_s, '.'),
                fmt_ts(sub.end_s, '.'),
                sub.text
            ));
        }
        out
    }

    pub fn to_srt(&self) -> String {
        let mut out = String::new();
        for (i, sub) in self.subtitles.iter().enumerate() {
            out.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                i + 1,
                fmt_ts(sub.start_s, ','),
                fmt_ts(sub.end_s, ','),
                sub.text
            ));
        }
        out
    }
}

fn fmt_ts(secs: f64, sep: char) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h:02}:{m:02}:{s:02}{sep}{ms:03}")
}

fn cb_to_linear(cb: i16) -> f64 {
    db_to_linear(cb as f64 / 100.0)
}

fn db_to_linear(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}
