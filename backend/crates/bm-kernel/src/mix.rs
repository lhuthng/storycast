//! `merge.mix`: a chapter's takes mixed to one mp3, and its cue sheet
//! (spec §4, §10, §22).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::{
    Anchor, ChapterAudio, Cue, CueKind, CueSheet, Script, SoundTake, Take, TimedCue,
};
use crate::ids::{ChapterId, LineId, TakeId, Unit};
use crate::ledger::ArtifactRecord;
use crate::settings::Settings;
use crate::store::{BlobKind, BlobRef};
use crate::workspace::Workspace;

mod collect;
mod graph;
mod path;
mod render;
mod settings;
mod timeline;

pub(crate) use collect::collect;
pub(crate) use path::{output_path, output_rel_path, write_output};
pub(crate) use render::{check_audio, check_cue_sheet, render, MixOutput};
pub(crate) use settings::MixSettings;

#[derive(Debug)]
pub(crate) enum MixError {
    Config { code: &'static str, why: String },
    Failed { code: &'static str, why: String },
}

impl MixError {
    pub(crate) fn failed(code: &'static str, why: impl Into<String>) -> MixError {
        MixError::Failed {
            code,
            why: why.into(),
        }
    }

    pub(crate) fn message(&self) -> &str {
        match self {
            MixError::Config { why, .. } | MixError::Failed { why, .. } => why,
        }
    }
}

#[cfg(test)]
mod tests;
