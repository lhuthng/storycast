//! Binary `.sco` container (`SCSO` magic + typed chunks) and data model.

use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAGIC: [u8; 4] = *b"SCSO";
pub const FORMAT_VERSION: u16 = 1;

const TAG_META: [u8; 4] = *b"META";
const TAG_POOL: [u8; 4] = *b"POOL";
const TAG_CAST: [u8; 4] = *b"CAST";
const TAG_FXTB: [u8; 4] = *b"FXTB";
const TAG_LINE: [u8; 4] = *b"LINE";
const TAG_ACMP: [u8; 4] = *b"ACMP";
const TAG_DUCK: [u8; 4] = *b"DUCK";
const TAG_TEXT: [u8; 4] = *b"TEXT";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScoreError {
    TooShort,
    BadMagic([u8; 4]),
    UnsupportedVersion(u16),
    TruncatedChunk([u8; 4]),
    MissingChunk([u8; 4]),
    Codec(String),
}

impl fmt::Display for ScoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScoreError::TooShort => write!(f, "score header truncated"),
            ScoreError::BadMagic(m) => write!(f, "bad score magic: {m:?}"),
            ScoreError::UnsupportedVersion(v) => write!(f, "unsupported score version: {v}"),
            ScoreError::TruncatedChunk(t) => {
                write!(f, "truncated chunk {}", String::from_utf8_lossy(t))
            }
            ScoreError::MissingChunk(t) => {
                write!(f, "missing required chunk {}", String::from_utf8_lossy(t))
            }
            ScoreError::Codec(e) => write!(f, "score codec error: {e}"),
        }
    }
}

impl std::error::Error for ScoreError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackKind {
    Bed,
    Music,
    Hit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FxEngine {
    Sox,
    Ffmpeg,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FxChain {
    pub engine: FxEngine,
    pub raw: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnchorEdge {
    Start,
    End,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScoreAnchor {
    ChapterStart { offset_ms: i32 },
    ChapterEnd { offset_ms: i32 },
    LineEdge {
        line_id: u32,
        edge: AnchorEdge,
        offset_ms: i32,
    },
    /// Mid-line cue anchor resolved via `POOL[line.asset].marks[cue_index] / speed`.
    LineMark {
        line_id: u32,
        cue_index: u32,
        offset_ms: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FadeDefaults {
    pub bed_in_ms: u16,
    pub bed_out_ms: u16,
    pub bed_end_ms: u16,
    pub music_in_ms: u16,
    pub music_out_ms: u16,
    pub music_xfade_ms: u16,
    pub hit_ms: u16,
    pub hit_stop_ms: u16,
    pub hit_tail_ms: u16,
}

impl Default for FadeDefaults {
    fn default() -> Self {
        Self {
            bed_in_ms: 1500,
            bed_out_ms: 1500,
            bed_end_ms: 2000,
            music_in_ms: 1200,
            music_out_ms: 2000,
            music_xfade_ms: 2500,
            hit_ms: 20,
            hit_stop_ms: 200,
            hit_tail_ms: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoreMeta {
    pub book_id: String,
    pub chapter_id: String,
    pub sample_rate: u32,
    /// Index into `Score::lines` for the title take, if present.
    pub title_take: Option<u16>,
    pub global_speed: f32,
    pub line_gap_ms: u16,
    pub max_beats: u8,
    pub fades: FadeDefaults,
    /// Centi-dB (e.g. -1600 = -16.00 LUFS).
    pub loudness_target_cb: i16,
    /// Centi-dB (e.g. -150 = -1.50 dBTP).
    pub peak_db_cb: i16,
    /// Centi-dB tail gain for hit cues when speech resumes (0 = 1.0x).
    pub tail_gain_cb: i16,
}

impl Default for ScoreMeta {
    fn default() -> Self {
        Self {
            book_id: String::new(),
            chapter_id: String::new(),
            sample_rate: 48_000,
            title_take: None,
            global_speed: 1.0,
            line_gap_ms: 350,
            max_beats: 4,
            fades: FadeDefaults::default(),
            loudness_target_cb: -1600,
            peak_db_cb: -150,
            tail_gain_cb: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PoolKind {
    Speech {
        take_id: String,
        /// `(cue_index, offset_ms)` from `Take.marks`.
        marks: Vec<(u32, u32)>,
    },
    Sound {
        track: TrackKind,
        looped: bool,
        level_cb: i16,
        hold_ms: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolAsset {
    pub asset_ref: String,
    pub kind: PoolKind,
    pub duration_ms: u32,
    pub sample_rate: u32,
    pub channels: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastSpeaker {
    pub entity_id: String,
    pub name: String,
    pub voice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreLine {
    pub id: u32,
    pub speaker: u16,
    pub asset: u16,
    pub duration_ms: u32,
    /// Unscaled tail padding after speech (not divided by speed).
    pub tail_ms: u16,
    /// Optional planner override; falls back to `META.line_gap_ms`.
    pub gap_ms: Option<u16>,
    pub fade_in_ms: u16,
    pub fade_out_ms: u16,
    pub fx_sox: Option<u16>,
    pub fx_ffmpeg: Option<u16>,
    pub gain_cb: i16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccompCue {
    pub track: TrackKind,
    pub asset: u16,
    pub cue_index: u32,
    pub start_anchor: ScoreAnchor,
    pub end_anchor: Option<ScoreAnchor>,
    pub hold_ms: Option<u32>,
    pub looped: bool,
    pub loop_xfade_ms: u16,
    pub base_gain_cb: i16,
    pub fade_in_ms: Option<u16>,
    pub fade_out_ms: Option<u16>,
    pub tail_gain_cb: i16,
    pub pause_gain_cb: i16,
    pub ramp_ms: u16,
    pub oneshot_out_ms: u16,
    /// Optional beat pause added after an end-anchored line when selected.
    pub beat_pause_ms: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuckParams {
    /// Amplitude threshold × 1000 (e.g. 20 = 0.02).
    pub threshold_milli: u16,
    /// Compression ratio × 1000 (e.g. 6000 = 6.0).
    pub ratio_milli: u16,
    pub attack_ms: u16,
    pub release_ms: u16,
    /// Linear voice-key gain multiplier × 1000 before `title_end` (0..=1000).
    pub head_key_milli: u16,
}

impl Default for DuckParams {
    fn default() -> Self {
        Self {
            threshold_milli: 20,
            ratio_milli: 6000,
            attack_ms: 20,
            release_ms: 400,
            head_key_milli: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineText {
    pub line_id: u32,
    pub text: String,
}

/// Complete chapter Score decoded from or encoded into `.sco` binary bytes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Score {
    pub meta: ScoreMeta,
    pub pool: Vec<PoolAsset>,
    pub cast: Vec<CastSpeaker>,
    pub fx_table: Vec<FxChain>,
    pub lines: Vec<ScoreLine>,
    pub accompaniment: Vec<AccompCue>,
    pub duck: DuckParams,
    pub text: Vec<LineText>,
}

impl Score {
    pub fn encode(&self) -> Result<Vec<u8>, ScoreError> {
        let mut out = Vec::with_capacity(2048);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        write_chunk(&mut out, TAG_META, &self.meta)?;
        write_chunk(&mut out, TAG_POOL, &self.pool)?;
        if !self.cast.is_empty() {
            write_chunk(&mut out, TAG_CAST, &self.cast)?;
        }
        if !self.fx_table.is_empty() {
            write_chunk(&mut out, TAG_FXTB, &self.fx_table)?;
        }
        write_chunk(&mut out, TAG_LINE, &self.lines)?;
        if !self.accompaniment.is_empty() {
            write_chunk(&mut out, TAG_ACMP, &self.accompaniment)?;
        }
        write_chunk(&mut out, TAG_DUCK, &self.duck)?;
        if !self.text.is_empty() {
            write_chunk(&mut out, TAG_TEXT, &self.text)?;
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ScoreError> {
        if bytes.len() < 8 {
            return Err(ScoreError::TooShort);
        }
        let magic: [u8; 4] = bytes[0..4].try_into().unwrap();
        if magic != MAGIC {
            return Err(ScoreError::BadMagic(magic));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != FORMAT_VERSION {
            return Err(ScoreError::UnsupportedVersion(version));
        }
        let _flags = u16::from_le_bytes([bytes[6], bytes[7]]);

        let mut meta: Option<ScoreMeta> = None;
        let mut pool: Option<Vec<PoolAsset>> = None;
        let mut lines: Option<Vec<ScoreLine>> = None;
        let mut cast = Vec::new();
        let mut fx_table = Vec::new();
        let mut accompaniment = Vec::new();
        let mut duck = DuckParams::default();
        let mut text = Vec::new();

        let mut pos = 8usize;
        while pos < bytes.len() {
            if pos + 8 > bytes.len() {
                return Err(ScoreError::TooShort);
            }
            let tag: [u8; 4] = bytes[pos..pos + 4].try_into().unwrap();
            let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
            pos += 8;
            if pos.checked_add(len).is_none_or(|end| end > bytes.len()) {
                return Err(ScoreError::TruncatedChunk(tag));
            }
            let payload = &bytes[pos..pos + len];
            pos += len;

            match tag {
                TAG_META => meta = Some(read_payload(payload)?),
                TAG_POOL => pool = Some(read_payload(payload)?),
                TAG_CAST => cast = read_payload(payload)?,
                TAG_FXTB => fx_table = read_payload(payload)?,
                TAG_LINE => lines = Some(read_payload(payload)?),
                TAG_ACMP => accompaniment = read_payload(payload)?,
                TAG_DUCK => duck = read_payload(payload)?,
                TAG_TEXT => text = read_payload(payload)?,
                // Unknown chunks are skipped for forward compatibility.
                _ => {}
            }
        }

        Ok(Score {
            meta: meta.ok_or(ScoreError::MissingChunk(TAG_META))?,
            pool: pool.ok_or(ScoreError::MissingChunk(TAG_POOL))?,
            cast,
            fx_table,
            lines: lines.ok_or(ScoreError::MissingChunk(TAG_LINE))?,
            accompaniment,
            duck,
            text,
        })
    }

    /// Human-readable summary for `bm inspect`.
    pub fn summary(&self) -> String {
        let resolved = self.resolve(&crate::PlaybackControls::default());
        format!(
            "Score v{FORMAT_VERSION} book={} chapter={} sr={}Hz speed={:.2}x\n  \
             lines={} cues={} pool={} cast={} fx={} text={}\n  \
             duration={:.2}s title_end={:?} loudness={:.2}LUFS peak={:.2}dB",
            self.meta.book_id,
            self.meta.chapter_id,
            self.meta.sample_rate,
            self.meta.global_speed,
            self.lines.len(),
            self.accompaniment.len(),
            self.pool.len(),
            self.cast.len(),
            self.fx_table.len(),
            self.text.len(),
            resolved.total_s,
            resolved.title_end_s,
            self.meta.loudness_target_cb as f64 / 100.0,
            self.meta.peak_db_cb as f64 / 100.0,
        )
    }
}

fn write_chunk<T: Serialize>(
    out: &mut Vec<u8>,
    tag: [u8; 4],
    value: &T,
) -> Result<(), ScoreError> {
    let payload = postcard::to_stdvec(value).map_err(|e| ScoreError::Codec(e.to_string()))?;
    let len = u32::try_from(payload.len())
        .map_err(|_| ScoreError::Codec("chunk exceeds u32 length".to_owned()))?;
    out.extend_from_slice(&tag);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(())
}

fn read_payload<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<T, ScoreError> {
    postcard::from_bytes(payload).map_err(|e| ScoreError::Codec(e.to_string()))
}
