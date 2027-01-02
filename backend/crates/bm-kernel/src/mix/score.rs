//! Builds and stores a compact binary `.sco` `ScoreSheet` from a `MixPlan`.

use std::collections::HashMap;

use bm_score::{
    AccompCue, AnchorEdge, DuckParams, FxChain, FxEngine, LineText, PoolAsset, PoolKind, Score,
    ScoreAnchor, ScoreLine, ScoreMeta, TrackKind,
};

use super::plan::MixPlan;
use super::*;
use crate::contracts::{Anchor, CueKind, Edge, LinePos, ScoreSheet, Take};

const MIX_RATE: u32 = 48_000;

fn linear_to_cb(g: f64) -> i16 {
    if !g.is_finite() || g <= 1e-6 {
        return -6000;
    }
    let db = 20.0 * g.log10();
    (db * 100.0).round().clamp(-6000.0, 2400.0) as i16
}

fn sec_to_u16_ms(secs: f64) -> u16 {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    (secs * 1000.0).round().clamp(0.0, u16::MAX as f64) as u16
}

fn sec_to_u32_ms(secs: f64) -> u32 {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    (secs * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32
}

/// Composes a binary `.sco` Score blob from `plan` and stores it as `BlobKind::Score`.
pub(crate) fn compose_score(ws: &Workspace, plan: &MixPlan) -> Result<ScoreSheet, MixError> {
    let mut pool: Vec<PoolAsset> = Vec::new();
    let mut pool_idx: HashMap<String, u16> = HashMap::new();
    let mut fx_table: Vec<FxChain> = Vec::new();
    let mut fx_idx: HashMap<(u8, String), u16> = HashMap::new();

    let mut intern_fx = |engine: FxEngine, raw: &str| -> Option<u16> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let tag = match engine {
            FxEngine::Sox => 0u8,
            FxEngine::Ffmpeg => 1u8,
        };
        if let Some(&idx) = fx_idx.get(&(tag, trimmed.to_owned())) {
            return Some(idx);
        }
        let idx = u16::try_from(fx_table.len()).ok()?;
        fx_table.push(FxChain {
            engine,
            raw: trimmed.to_owned(),
        });
        fx_idx.insert((tag, trimmed.to_owned()), idx);
        Some(idx)
    };

    let script_opt: Option<Script> = ws
        .ledger()
        .current("Script", &Unit::Chapter { id: plan.chapter })
        .and_then(|rec| ws.store().get_json::<Script>(&rec.hash).ok());
    let title_offset = usize::from(plan.title_end.is_some());
    let mut line_index_by_id: HashMap<String, u32> = HashMap::new();
    if let Some(script) = &script_opt {
        for (i, line) in script.lines.iter().enumerate() {
            line_index_by_id.insert(line.id.to_string(), (i + title_offset) as u32);
        }
    }

    // Collect real Take.marks keyed by audio blob hash so POOL carries take-local cue marks.
    let mut marks_by_audio: HashMap<String, (String, Vec<(u32, u32)>)> = HashMap::new();
    if let Ok(Some(collected)) = super::collect(ws, plan.chapter) {
        for tv in &collected.takes {
            if let Ok(take) = serde_json::from_value::<Take>(tv.clone()) {
                let marks: Vec<(u32, u32)> = take
                    .marks
                    .iter()
                    .map(|(&cue_idx, &secs)| (cue_idx, sec_to_u32_ms(secs)))
                    .collect();
                marks_by_audio.insert(take.audio.hash.to_string(), (take.id.to_string(), marks));
            }
        }
    }

    let mut lines: Vec<ScoreLine> = Vec::with_capacity(plan.speech.len());
    let mut prev_end = 0.0_f64;
    let global_speed = plan
        .speech
        .first()
        .map(|s| s.speed as f32)
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(1.0);

    for (i, slice) in plan.speech.iter().enumerate() {
        let key = slice.hash.to_string();
        let asset = if let Some(&idx) = pool_idx.get(&key) {
            idx
        } else {
            let idx = u16::try_from(pool.len())
                .map_err(|_| MixError::failed("score_overflow", "pool exceeds u16"))?;
            let (take_id, marks) = marks_by_audio
                .get(&key)
                .cloned()
                .unwrap_or_else(|| (format!("{}#s{i}", plan.chapter), Vec::new()));
            pool.push(PoolAsset {
                asset_ref: key.clone(),
                kind: PoolKind::Speech { take_id, marks },
                duration_ms: sec_to_u32_ms(slice.dur * slice.speed),
                sample_rate: MIX_RATE,
                channels: 1,
            });
            pool_idx.insert(key, idx);
            idx
        };

        let gap_ms = if i == 0 {
            None
        } else {
            let raw_gap = ((slice.start - prev_end) * slice.speed).max(0.0);
            Some(sec_to_u16_ms(raw_gap))
        };
        let tail_ms = sec_to_u16_ms(slice.tail_s);
        let spoken_dur_s = (slice.dur - slice.tail_s).max(0.0);
        prev_end = slice.start + spoken_dur_s;

        let fx_sox = slice
            .sox
            .as_deref()
            .and_then(|s| intern_fx(FxEngine::Sox, s));
        let fx_ffmpeg = slice
            .ffmpeg_fx
            .as_deref()
            .and_then(|s| intern_fx(FxEngine::Ffmpeg, s));

        lines.push(ScoreLine {
            id: i as u32,
            speaker: 0,
            asset,
            duration_ms: sec_to_u32_ms(spoken_dur_s * slice.speed),
            tail_ms,
            gap_ms,
            fade_in_ms: sec_to_u16_ms(slice.fade_in),
            fade_out_ms: sec_to_u16_ms(slice.fade_out),
            fx_sox,
            fx_ffmpeg,
            gain_cb: 0,
        });
    }

    let mut accompaniment: Vec<AccompCue> = Vec::with_capacity(plan.cues.len());
    for (i, cue) in plan.cues.iter().enumerate() {
        let track = match cue.track {
            CueKind::Bed => TrackKind::Bed,
            CueKind::Music => TrackKind::Music,
            CueKind::Hit => TrackKind::Hit,
        };
        let key = cue.hash.to_string();
        let asset = if let Some(&idx) = pool_idx.get(&key) {
            idx
        } else {
            let idx = u16::try_from(pool.len())
                .map_err(|_| MixError::failed("score_overflow", "pool exceeds u16"))?;
            pool.push(PoolAsset {
                asset_ref: key.clone(),
                kind: PoolKind::Sound {
                    track,
                    looped: cue.looped,
                    level_cb: linear_to_cb(cue.base_gain),
                    hold_ms: Some(sec_to_u32_ms(cue.dur)),
                },
                duration_ms: sec_to_u32_ms(cue.dur),
                sample_rate: MIX_RATE,
                channels: 1,
            });
            pool_idx.insert(key, idx);
            idx
        };

        let cue_index = (i + 1) as u32;
        let start_anchor = script_opt
            .as_ref()
            .and_then(|sc| sc.cues.get(i))
            .map(|sc_cue| match &sc_cue.anchor {
                Anchor::Start => ScoreAnchor::ChapterStart { offset_ms: 0 },
                Anchor::End => ScoreAnchor::ChapterEnd { offset_ms: 0 },
                Anchor::Line { line, pos } => {
                    let Some(&line_id) = line_index_by_id.get(&line.to_string()) else {
                        return ScoreAnchor::ChapterStart {
                            offset_ms: sec_to_u32_ms(cue.start) as i32,
                        };
                    };
                    match pos {
                        LinePos::Edge(Edge::Start) => ScoreAnchor::LineEdge {
                            line_id,
                            edge: AnchorEdge::Start,
                            offset_ms: 0,
                        },
                        LinePos::Edge(Edge::End) => ScoreAnchor::LineEdge {
                            line_id,
                            edge: AnchorEdge::End,
                            offset_ms: 0,
                        },
                        LinePos::Offset(_) => ScoreAnchor::LineMark {
                            line_id,
                            cue_index,
                            offset_ms: 0,
                        },
                    }
                }
            })
            .unwrap_or_else(|| ScoreAnchor::ChapterStart {
                offset_ms: sec_to_u32_ms(cue.start) as i32,
            });

        accompaniment.push(AccompCue {
            track,
            asset,
            cue_index,
            start_anchor,
            end_anchor: None,
            hold_ms: (track != TrackKind::Hit).then(|| sec_to_u32_ms(cue.dur)),
            looped: cue.looped,
            loop_xfade_ms: sec_to_u16_ms(cue.loop_xfade_s),
            base_gain_cb: linear_to_cb(cue.base_gain),
            fade_in_ms: Some(sec_to_u16_ms(cue.fade_in)),
            fade_out_ms: Some(sec_to_u16_ms(cue.fade_out)),
            tail_gain_cb: linear_to_cb(cue.tail_gain),
            pause_gain_cb: linear_to_cb(cue.pause_gain),
            ramp_ms: sec_to_u16_ms(cue.ramp_s),
            oneshot_out_ms: sec_to_u16_ms(cue.oneshot_out_s),
            beat_pause_ms: 0,
        });
    }

    // Attach transcript lines from current Script when available (for captions).
    let mut text = Vec::new();
    if let Some(script) = &script_opt {
        for (i, line) in script.lines.iter().enumerate() {
            text.push(LineText {
                line_id: (i + title_offset) as u32,
                text: line.text.clone(),
            });
        }
    }

    let score = Score {
        meta: ScoreMeta {
            book_id: ws.name().to_owned(),
            chapter_id: plan.chapter.to_string(),
            sample_rate: MIX_RATE,
            title_take: plan.title_end.map(|_| 0),
            global_speed,
            line_gap_ms: 0,
            max_beats: 0,
            loudness_target_cb: (plan.loudness * 100.0).round() as i16,
            peak_db_cb: (plan.peak_db * 100.0).round() as i16,
            ..ScoreMeta::default()
        },
        pool,
        cast: Vec::new(),
        fx_table,
        lines,
        accompaniment,
        duck: DuckParams {
            threshold_milli: (plan.duck.threshold * 1000.0).round().clamp(0.0, 65535.0) as u16,
            ratio_milli: (plan.duck.ratio * 1000.0).round().clamp(0.0, 65535.0) as u16,
            attack_ms: plan.duck.attack_ms.min(u16::MAX as u32) as u16,
            release_ms: plan.duck.release_ms.min(u16::MAX as u32) as u16,
            head_key_milli: (plan.duck.head_key * 1000.0).round().clamp(0.0, 1000.0) as u16,
        },
        text,
    };

    let bytes = score
        .encode()
        .map_err(|e| MixError::failed("score_encode", format!("encoding .sco: {e}")))?;
    let blob = ws
        .store()
        .put(BlobKind::Score, &bytes)
        .map_err(|e| MixError::failed("score_store", format!("storing .sco: {e:#}")))?;

    Ok(ScoreSheet {
        chapter: plan.chapter,
        score: blob,
        duration: plan.total,
        sample_rate: MIX_RATE,
    })
}
