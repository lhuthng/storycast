//! Shared pure-Rust schemas for Storycast: global defaults, workspace
//! descriptors (`.storycast`), and configurable mix output settings.

mod config;
mod control;
mod descriptor;
mod logs;
mod mix;
mod preflight;
mod probe;
mod registry;
mod worker;

pub use config::{
    default_config, resolve_config, DefaultConfig, ResolvedConfig, StoreConfig, DEFAULT_CONFIG_JSON,
};
pub use control::{
    ActiveTaskInfo, ConfiguredWorker, ControlEvent, GrantScope, HealthResponse, ConductorLock,
    WorkerGrantClaims, WorkerGrantResponse, WorkerKind, WorkerPolicyPatch, WorkerSummary,
};
pub use descriptor::{
    find_descriptor, WorkspaceDescriptor, WorkspaceLocation, DESCRIPTOR_EXT, DESCRIPTOR_VERSION,
};
pub use logs::{ChapterRef, LogFilter, LogLevel, LogRecord, LogSource};
pub use mix::{
    MixOutputConfig, MixOutputFormat, MixOutputQuality, SegmentAudioConfig, SegmentAudioFormat,
};
pub use preflight::{
    InstallPackRequest, PreflightFix, PreflightIssue, PreflightReport, PreflightSeverity,
};
pub use probe::{HostProbe, ProbeRequest};
pub use registry::{
    CatalogEntry, MergedPack, PackFile, PackKind, PackManifest, PackStatus, RegistryIndex,
};
pub use worker::{AutoOffMode, AutoOffPolicy, PriorityChain, TaskPriorityEntry, TaskState};
