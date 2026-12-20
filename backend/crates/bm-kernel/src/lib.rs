//! Kernel of the remade pipeline: contracts, ids, keys, the store, the ledger,
//! the functions, and the loop that runs a step on a unit.

mod book;
mod boxes;
mod cache;
mod contracts;
mod decl;
mod failure;
mod fleet;
mod functions;
mod hex;
mod host;
mod ids;
mod inductor;
mod job;
mod keys;
mod ledger;
mod lua;
mod ops;
mod origins;
mod protocol;
mod runner;
mod settings;
mod steps;
mod store;
#[cfg(test)]
mod testkit;
mod tokens;
mod wire;
mod worker;
mod workspace;

pub use book::{Book, ChapterKind, Node, NodeId, NodeKind};
pub use boxes::Boxes;
pub use cache::Cache;
pub use contracts::{fits, version};
pub use contracts::{
    Anchor, Anonymous, Attribution, Cast, CastEntry, ChapterAudio, ChapterText, Contract,
    CrawlResult, Cue, CueKind, CueSheet, Dropped, Edit, EditBy, Event, EventType, Finding,
    Judgment, Line, Page, PreparedPart, RawPage, Script, Slot, SoundCues, SoundTake, SourceText,
    SpeakerCall, StagedPart, Take, TakeSpec, TextSlice, TimedCue, Token, TranslatedText, Warning,
};
pub use decl::{decl, Decl, KernelOp};
pub use failure::{Action, Failure, FailureKind, Verdict};
pub use fleet::{stop, Listen, Timing};
pub use functions::{Block, Function, MapScope, Parts, Point, Pool, Prompt};
pub use ids::{ChapterId, EntityId, EventId, LineId, PartId, Speaker, TakeId, Unit};
pub use inductor::Inductor;
pub use job::{AtHand, Carried, Done, Packet, Source};
pub use keys::{artifact_key, impl_hash, sha256, Hash32, Key, KeyBuilder};
pub use ledger::{ArtifactRecord, JobEvent, Ledger, LogEvent, LogKind, Status};
pub use lua::{Context, Fault, Limits, Said, Vm};
pub use ops::{apply, Mode, Op, OpClass, OpResult, Target};
pub use origins::{select, Origin, OriginKind};
pub use protocol::{new_secret, secret_matches, Message, INTERFACE};
pub use runner::Outcome;
pub use settings::Settings;
pub use steps::{hooks, jumps, kind, next, Hook, Jump, Kind, Scope, Stage, StepId};
pub use store::{BlobKind, BlobRef, Store};
pub use tokens::{hash, tokens, Lexeme};
pub use wire::{
    blob_bytes, read_frame, write_blob, write_end, write_message, write_need, write_want, Entry,
    Frame,
};
pub use worker::{Ended, Worker};
pub use workspace::Workspace;
