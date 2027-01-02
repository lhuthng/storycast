//! The typed shapes passed between steps (spec §6). Every one is plain data.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{ChapterId, EntityId, EventId, LineId, PartId, Speaker, TakeId};
use crate::keys::Hash32;
use crate::store::BlobRef;

/// A named, versioned shape. A minor addition rekeys nothing; a major change
/// rekeys its step.
pub trait Contract: Serialize + DeserializeOwned {
    const NAME: &'static str;
    const MAJOR: u8;
    const MINOR: u8;
}

macro_rules! contract {
    ($($ty:ty),+ $(,)?) => {
        $(impl Contract for $ty {
            const NAME: &'static str = stringify!($ty);
            const MAJOR: u8 = 1;
            const MINOR: u8 = 0;
        })+
    };
}
pub(crate) use contract;

/// Every contract, by name. The check macro is applied to the one that fits.
macro_rules! named {
    ($check:ident, $name:expr) => {
        match $name {
            "Book" => $check!(crate::book::Book),
            "Bible" => $check!(crate::bible::Bible),
            "BibleChange" => $check!(crate::bible::BibleChange),
            "RawPage" => $check!(RawPage),
            "CrawlResult" => $check!(CrawlResult),
            "SourceText" => $check!(SourceText),
            "TranslatedText" => $check!(TranslatedText),
            "ChapterText" => $check!(ChapterText),
            "Judgment" => $check!(Judgment),
            "PreparedPart" => $check!(PreparedPart),
            "Attribution" => $check!(Attribution),
            "StagedPart" => $check!(StagedPart),
            "SoundCues" => $check!(SoundCues),
            "Script" => $check!(Script),
            "TakeSpec" => $check!(TakeSpec),
            "Take" => $check!(Take),
            "SoundTake" => $check!(SoundTake),
            "ChapterAudio" => $check!(ChapterAudio),
            "CueSheet" => $check!(CueSheet),
            "ScoreSheet" => $check!(ScoreSheet),
            "Cast" => $check!(Cast),
            other => Err(format!("no contract is named {other:?}")),
        }
    };
}

/// The value as the contract of that name holds it: what fits, and nothing
/// the contract has no field for (spec §6).
pub fn shaped(name: &str, json: &Value) -> Result<Value, String> {
    macro_rules! shaped {
        ($ty:ty) => {{
            let typed: $ty = serde_json::from_value(json.clone())
                .map_err(|e| format!("not a {}: {e}", stringify!($ty)))?;
            serde_json::to_value(typed).map_err(|e| e.to_string())
        }};
    }
    named!(shaped, name)
}

/// Whether a value fits the contract of that name (spec §6).
pub fn fits(name: &str, json: &Value) -> Result<(), String> {
    shaped(name, json).map(|_| ())
}

/// Every blob reference inside a stored value: an object with a blob's
/// `kind`, `hash` and `size`, as the contracts refer to bytes in the store.
pub(crate) fn blob_refs(value: &Value, out: &mut Vec<BlobRef>) {
    if let Value::Array(items) = value {
        items.iter().for_each(|item| blob_refs(item, out));
    }
    if let Some(fields) = value.as_object() {
        if let Ok(blob) = serde_json::from_value::<BlobRef>(value.clone()) {
            out.push(blob);
            return;
        }
        for field in fields.values() {
            blob_refs(field, out);
        }
    }
}

/// The `[major, minor]` version of the contract of that name.
pub fn version(name: &str) -> Result<[u8; 2], String> {
    macro_rules! version {
        ($ty:ty) => {
            Ok([<$ty as Contract>::MAJOR, <$ty as Contract>::MINOR])
        };
    }
    named!(version, name)
}

/// One fetched page; its bytes live in the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub url: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: BlobRef,
}

/// Every page `crawl.fetch` fetched for one chapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawPage {
    pub pages: Vec<Page>,
}

/// What a crawler extracts from a chapter's pages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrawlResult {
    pub chapter: ChapterId,
    pub url: String,
    pub title: String,
    pub text: String,
    pub language: String,
}

/// A chapter's clean text, as paragraphs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceText {
    pub chapter: ChapterId,
    pub title: String,
    pub language: String,
    pub paragraphs: Vec<String>,
}

/// One slice of a text, by byte offsets into the joined text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSlice {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// A translation, in the slices it was made in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslatedText {
    pub chapter: ChapterId,
    pub parts: Vec<TextSlice>,
    pub joined: String,
}

/// Who changed a piece of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditBy {
    Model,
    You,
}

/// One change repair, or you, made to a chapter's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    pub by: EditBy,
}

/// The text every later digest step reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterText {
    pub chapter: ChapterId,
    pub language: String,
    pub paragraphs: Vec<String>,
    pub edits: Vec<Edit>,
}

/// One thing the judge found wrong in a part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub start: usize,
    pub end: usize,
    pub code: String,
    pub why: String,
}

/// The judge's answer for one part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Judgment {
    pub part: PartId,
    pub accepted: bool,
    pub findings: Vec<Finding>,
}

/// The kind of an event: the core vocabulary's event kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventType {
    Narration,
    // Old artifacts named this kind "system".
    #[serde(alias = "system")]
    Dialogue,
    Thought,
}

/// One event of a prepared part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    pub kind: EventType,
    pub text: String,
}

/// A slice of a chapter, sized to fit one call (spec §16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedPart {
    pub id: PartId,
    pub start: usize,
    pub end: usize,
    pub events: Vec<Event>,
}

/// An anonymous speaker as attribution names it, by a number local to its part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anonymous {
    pub n: u32,
    pub profile: String,
}

/// Who says one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerCall {
    pub event: EventId,
    pub speaker: Speaker,
}

/// Who says what in one part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    pub part: PartId,
    pub speakers: Vec<SpeakerCall>,
    pub roster: Vec<EntityId>,
    pub anonymous: Vec<Anonymous>,
    pub thoughts: Vec<EventId>,
}

/// A written sound, marked in a line: `class` and `phrase` come from the
/// pack's vocabulary; the offsets count characters in the line's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub class: String,
    pub phrase: String,
    pub start: usize,
    pub end: usize,
    pub reason: String,
}

/// One line of speech: consecutive events, one speaker, their text unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub id: LineId,
    pub sources: Vec<EventId>,
    pub speaker: Speaker,
    pub text: String,
    pub mood: Vec<String>,
    pub tokens: Vec<Token>,
}

/// An event that is spoken by nobody, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dropped {
    pub event: EventId,
    pub reason: String,
}

/// What staging makes of one part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedPart {
    pub part: PartId,
    pub lines: Vec<Line>,
    pub dropped: Vec<Dropped>,
}

/// A line edge: before the first character or after the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edge {
    Start,
    End,
}

/// Where on a line a cue sits: at an edge or at a character offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LinePos {
    Edge(Edge),
    Offset(usize),
}

fn line_end() -> LinePos {
    LinePos::Edge(Edge::End)
}

/// Where a cue sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Anchor {
    Start,
    #[serde(alias = "after")]
    Line {
        line: LineId,
        #[serde(default = "line_end")]
        pos: LinePos,
    },
    End,
}

/// The kind of a sound cue: the core vocabulary's cue kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CueKind {
    Bed,
    Hit,
    Music,
}

/// A sound between lines: tags only, never an asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    pub anchor: Anchor,
    pub kind: CueKind,
    pub tags: Vec<String>,
    pub negative_tags: Vec<String>,
    pub hold: Option<f64>,
    pub level: Option<f64>,
}

/// Every cue of one chapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundCues {
    pub chapter: ChapterId,
    pub cues: Vec<Cue>,
}

/// Something worth a look that stopped nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    pub code: String,
    pub text: String,
}

/// A chapter ready to render: lines, cues, what was dropped and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Script {
    pub chapter: ChapterId,
    pub lines: Vec<Line>,
    pub cues: Vec<Cue>,
    pub dropped: Vec<Dropped>,
    pub warnings: Vec<Warning>,
    /// The anonymous speakers' profiles, by chapter number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anonymous: Vec<Anonymous>,
}

/// One marked cue in a take: its 1-based cue index and char offset in the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeMark {
    pub cue: u32,
    pub offset: usize,
}

/// What one take says and how it should sound, for any engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TakeSpec {
    pub id: TakeId,
    pub speaker: Speaker,
    pub voice: String,
    pub text: String,
    pub tokens: Vec<Token>,
    /// The line's moods and what the chains add; always an object.
    pub controls: Value,
    pub salt: u32,
    /// Where the chapter's marked sound cues land in `text`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<TakeMark>,
}

/// Speech that was made: the audio itself is a blob in the store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub id: TakeId,
    pub audio: BlobRef,
    pub format: String,
    /// In seconds.
    pub duration: f64,
    /// Each marked cue's exact seconds from the take's start, by cue index.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub marks: BTreeMap<u32, f64>,
}

/// A prepared sound file, and the pack asset it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundTake {
    pub take: Take,
    pub asset: Hash32,
    /// The resolved gain over the cue kind's level: cue, then pool entry, then 1.0.
    #[serde(default = "one")]
    pub level: f64,
    /// The resolved hold in seconds: cue, then pool entry, else none.
    #[serde(default)]
    pub hold: Option<f64>,
    /// Whether the chosen clip loops to fill its window.
    #[serde(default = "yes")]
    pub looped: bool,
}

fn one() -> f64 {
    1.0
}

fn yes() -> bool {
    true
}

/// A chapter, mixed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterAudio {
    pub chapter: ChapterId,
    pub audio: BlobRef,
    pub format: String,
    /// In seconds.
    pub duration: f64,
}

/// A cue placed on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimedCue {
    /// Seconds from the start of the chapter.
    pub at: f64,
    pub cue: Cue,
}

/// Timed cues for players.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueSheet {
    pub chapter: ChapterId,
    pub cues: Vec<TimedCue>,
}

/// Binary `.sco` Score artifact referencing a `BlobKind::Score` blob.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoreSheet {
    pub chapter: ChapterId,
    pub score: BlobRef,
    /// Planned duration in seconds.
    pub duration: f64,
    pub sample_rate: u32,
}

/// One voice, for one entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastEntry {
    pub entity: EntityId,
    pub voice: String,
    pub pinned: bool,
}

/// One reserved voice of an anonymous profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub profile: String,
    pub n: u32,
    pub voice: String,
}

/// Which voice speaks whom, one table per workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cast {
    pub version: u64,
    pub engine: String,
    pub entries: Vec<CastEntry>,
    pub slots: Vec<Slot>,
}

impl Cast {
    pub fn empty() -> Cast {
        Cast {
            version: 0,
            engine: String::new(),
            entries: Vec::new(),
            slots: Vec::new(),
        }
    }
}

contract!(
    RawPage,
    CrawlResult,
    SourceText,
    TranslatedText,
    ChapterText,
    Judgment,
    PreparedPart,
    Attribution,
    StagedPart,
    SoundCues,
    Script,
    TakeSpec,
    Take,
    SoundTake,
    ChapterAudio,
    CueSheet,
    ScoreSheet,
    Cast,
);

#[cfg(test)]
mod tests;
