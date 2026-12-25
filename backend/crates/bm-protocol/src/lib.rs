//! Shared pure-Rust schemas for Storycast: global defaults, workspace
//! descriptors (`.storycast`), and configurable mix output settings.

mod config;
mod descriptor;
mod mix;

pub use config::{
    default_config, resolve_config, DefaultConfig, ResolvedConfig, StoreConfig, DEFAULT_CONFIG_JSON,
};
pub use descriptor::{
    find_descriptor, WorkspaceDescriptor, WorkspaceLocation, DESCRIPTOR_EXT, DESCRIPTOR_VERSION,
};
pub use mix::{MixOutputConfig, MixOutputFormat};
