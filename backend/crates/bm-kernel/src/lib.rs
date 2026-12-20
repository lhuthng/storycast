//! Kernel of the remade pipeline: contracts, ids, keys, the store, the ledger
//! and the ops that change a workspace. No step runs here yet.

mod book;
mod contracts;
mod hex;
mod ids;
mod keys;
mod ledger;
mod ops;
mod settings;
mod steps;
mod store;
mod workspace;

pub use book::{Book, ChapterKind, Node, NodeId, NodeKind};
pub use contracts::{
    Anchor, Anonymous, Attribution, Cast, CastEntry, ChapterAudio, ChapterText, Contract,
    CrawlResult, Cue, CueKind, CueSheet, Dropped, Edit, EditBy, Event, EventType, Finding,
    Judgment, Line, Page, PreparedPart, RawPage, Script, Slot, SoundCues, SoundTake, SourceText,
    SpeakerCall, StagedPart, Take, TakeSpec, TextSlice, TimedCue, Token, TranslatedText, Warning,
};
pub use ids::{ChapterId, EntityId, EventId, LineId, PartId, Speaker, TakeId, Unit};
pub use keys::{artifact_key, impl_hash, sha256, Hash32, Key, KeyBuilder};
pub use ledger::{ArtifactRecord, Ledger, LogEvent, LogKind, Status};
pub use ops::{apply, Mode, Op, OpClass, OpResult, Target};
pub use settings::Settings;
pub use steps::{hooks, jumps, kind, next, Hook, Jump, Kind, Scope, Stage, StepId};
pub use store::{BlobKind, BlobRef, Store};
pub use workspace::Workspace;
