//! `merge.mix`: a chapter's takes mixed to one mp3, and its cue sheet
//! (spec §4, §10, §22).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::{ChapterAudio, CueSheet, Script};
use crate::ids::{ChapterId, TakeId, Unit};
use crate::ledger::ArtifactRecord;
use crate::settings::Settings;
use crate::store::BlobKind;
use crate::workspace::Workspace;

pub(crate) mod codec;
mod collect;
pub(crate) mod dsp;
mod path;
mod plan;
mod render;
mod score;

pub(crate) use collect::{chapter_audio_current, collect};
pub(crate) use path::{output_path, output_rel_path, write_output};
pub(crate) use plan::{decode, plan, PlanOutcome};
pub(crate) use render::{
    check_audio, check_audio_plan, check_cue_sheet, probe_tool, render, resolve_bin, MixOutput,
};
pub(crate) use score::compose_score;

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
