//! Kernel of the remade pipeline: contracts, ids, keys, the store, the ledger,
//! the functions, and the loop that runs a step on a unit.

mod auto_off;
mod bible;
mod book;
mod boxes;
mod build_info;
mod cache;
mod capability;
mod cast_studio;
mod chain;
mod contracts;
mod control;
mod decl;
mod engine;
mod failure;
mod fleet;
mod grant;
mod hex;
mod host;
mod health;
mod ids;
mod import;
mod conductor;
mod invariants;
mod job;
mod join;
mod keys;
mod ledger;
mod library;
mod lines;
mod logbus;
mod lua;
mod mix;
mod models;
mod ops;
mod origins;
mod parts;
mod paths;
mod preflight;
mod probe;
mod protocol;
mod provider;
mod provision;
mod registry;
mod retry;
mod runner;
mod script;
mod secrets;
mod settings;
mod setup;
mod sounds;
mod speak;
mod steps;
mod store;
#[cfg(test)]
mod testkit;
mod tier;
mod tls;
mod tokens;
mod update;
mod wire;
mod worker;
mod workspace;

pub use auto_off::{load_or_create_worker_id, AutoOffAction, AutoOffTracker};
pub use bible::{
    Bible, BibleChange, Entity, EntityChange, EntityKind, Glossary, GlossaryChange, Hint,
    HintChange, Name, NameChange, NameKind, PartMentions, Progress, ProgressChange, Relation,
    State, StateChange,
};
pub use book::{Book, ChapterKind, Node, NodeId, NodeKind};
pub use boxes::Boxes;
pub use build_info::{json as version_json, text as version_text, DIRTY, GIT_SHA, IS_DEV, RELEASE_TAG, TARGET, VERSION};
pub use cache::Cache;
pub use capability::detect as detect_capabilities;
pub use chain::Chain;
pub use contracts::{fits, version};
pub use contracts::{
    Anchor, Anonymous, Attribution, Cast, CastEntry, ChapterAudio, ChapterText, Contract,
    CrawlResult, Cue, CueKind, CueSheet, Dropped, Edge, Edit, EditBy, Event, EventType, Finding,
    Judgment, Line, LinePos, Page, PreparedPart, RawPage, Script, Slot, SoundCues, SoundTake,
    SourceText, SpeakerCall, StagedPart, Take, TakeMark, TakeSpec, TextSlice, TimedCue, Token,
    TranslatedText, Warning,
};
pub use decl::{decl, Decl};
pub use failure::{Action, Failure, FailureKind, Verdict};
pub use fleet::{stop, Listen, Timing};
pub use ids::{ChapterId, EntityId, EventId, LineId, PartId, Speaker, TakeId, Unit};
pub use import::{
    import_into_workspace, read_local, Granularity, ImportOptions, ImportSummary, ImportedBook,
    ImportedChapter,
};
pub use conductor::Conductor;
pub use job::{AtHand, Carried, Done, Packet, Source};
pub use join::JoinToken;
pub use keys::{artifact_key, impl_hash, sha256, Hash32, Key, KeyBuilder};
pub use ledger::{ArtifactRecord, JobEvent, Ledger, LogEvent, LogKind, Status};
pub use library::{Index, Library};
pub use lua::{Context, Fault, Limits, Said, Vm};
pub use ops::{apply, Mode, Op, OpClass, OpResult, Target};
pub use bm_protocol::{
    ActiveTaskInfo, default_config, find_descriptor, resolve_config, AutoOffMode, AutoOffPolicy, CatalogEntry,
    ChapterRef, ControlEvent, DefaultConfig, GrantScope, HealthResponse, HostProbe, ConductorLock,
    InstallPackRequest, LogFilter, LogLevel, LogRecord, LogSource, MergedPack, MixOutputConfig,
    MixOutputFormat, MixOutputQuality, PackFile, PackKind, PackManifest, PackStatus,
    PreflightFix, PreflightIssue, PreflightReport, PreflightSeverity, PriorityChain, ProbeRequest,
    RegistryIndex, ResolvedConfig, SegmentAudioConfig, SegmentAudioFormat, StoreConfig,
    TaskPriorityEntry,
    TaskState, WorkerGrantClaims, WorkerGrantResponse, WorkerPolicyPatch, WorkerSummary,
    WorkspaceDescriptor, WorkspaceLocation, DESCRIPTOR_EXT, DESCRIPTOR_VERSION,
};
pub use cast_studio::{
    apply_character_merge, apply_voice_replace, preview_character_merge, CharacterIndex,
    CharacterSummary, ImpactPreview, SegmentItem, SegmentPage,
};
pub use control::{ConductorHandle, ConductorServer, WorkerServer, WorkerServerHandle};
pub use grant::{mint_grant, now_unix, verify_grant};
pub use registry::{
    build_index, merge_index, scan_store, stage_store, FetchedIndex, InstallReport, Registry,
    StageReport,
};
pub use logbus::{format_human as format_log_human, pin_failure_tail, LogBus};
pub use paths::StorePaths;
pub use probe::{probe_local, probe_ssh};
pub use preflight::check_workspace;
pub use protocol::{new_secret, secret_matches, Message, INTERFACE};
pub use provision::{provision, provision_with_token, ProvisionOptions};
pub use setup::setup_engine;
pub use provider::{
    Auth, Backoff, Breaker, CallSpec, Capabilities, Cost, Endpoint, Policy, Provider, Reasoning,
    Runtime,
};
pub use runner::Outcome;
pub use script::{Block, MapScope, Parts, Point, Prompt};
pub use secrets::Secrets;
pub use settings::Settings;
pub use steps::{hooks, jumps, kind, next, Hook, Jump, Kind, Scope, Stage, StepId};
pub use tier::{Tier, Weights};
pub use update::{reexec, update, Updated};
pub use store::{BlobKind, BlobRef, Store};
pub use tokens::{hash, tokens, Lexeme};
pub use wire::{
    blob_bytes, read_frame, write_blob, write_end, write_message, write_need, write_want, Entry,
    Frame,
};
pub use worker::{Ended, Worker};
pub use workspace::{reset, ResetOptions, ResetSummary, Workspace};

use anyhow::Result;
use std::path::Path;

/// Stores a secret in a workspace's container.
pub fn secret_set(root: &Path, name: &str, key: &str, value: &str) -> Result<()> {
    let mut ws = Workspace::open(root, name)?;
    ws.secrets_mut().set(key, value)
}

/// Whether the workspace's container holds a secret by that name.
pub fn secret_has(root: &Path, name: &str, key: &str) -> Result<bool> {
    Ok(Workspace::open(root, name)?.secrets().has(key))
}
