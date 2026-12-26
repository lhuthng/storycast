//! Shared UI state types for the Storycast 3-pane obsidian studio.

use crate::client::{
    ChapterSummary, CharacterSummary, ImpactPreview, JoinInfo, ScriptEntry, SegmentPage,
};
use bm_protocol::{CatalogEntry, ConfiguredWorker, LogRecord, WorkerSummary};
use std::collections::BTreeMap;
use std::time::Instant;

/// Source selector for the Packs browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PackSource {
    #[default]
    Local,
    LiveR2,
}

/// Active main-stage view in the center canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CenterView {
    #[default]
    Fleet,
    Pipeline,
    Cast,
    Scripts,
    Packs,
    Settings,
}

impl CenterView {
    pub fn label(self) -> &'static str {
        match self {
            CenterView::Fleet => "Fleet",
            CenterView::Pipeline => "Chapters",
            CenterView::Cast => "Cast",
            CenterView::Scripts => "Scripts",
            CenterView::Packs => "Packs",
            CenterView::Settings => "Settings",
        }
    }
}

/// Category filter for the bottom-right Fleet event log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FleetLogFilter {
    #[default]
    All,
    Jobs,
    Errors,
}

impl FleetLogFilter {
    pub fn label(self) -> &'static str {
        match self {
            FleetLogFilter::All => "All",
            FleetLogFilter::Jobs => "Jobs",
            FleetLogFilter::Errors => "Errors",
        }
    }
}

/// Minimum level filter shown in the Inspector Logs tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFilterLevel {
    #[default]
    All,
    WarnPlus,
    ErrorOnly,
}

impl LogFilterLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogFilterLevel::All => "All",
            LogFilterLevel::WarnPlus => "Warn+",
            LogFilterLevel::ErrorOnly => "Error",
        }
    }
}

/// Active tab inside the right-hand Inspector drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Inductor,
    Worker,
    Chapter,
    Logs,
}

impl InspectorTab {
    pub fn label(self) -> &'static str {
        match self {
            InspectorTab::Inductor => "Inductor",
            InspectorTab::Worker => "Worker",
            InspectorTab::Chapter => "Chapter",
            InspectorTab::Logs => "Logs",
        }
    }
}

/// High-level pipeline stage used for task-colored glows, musical notes, and chapter state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStage {
    Crawl,
    Digest,
    Speak,
    Mix,
}

impl TaskStage {
    pub fn from_step(step: &str) -> Option<Self> {
        if step.starts_with("crawl") {
            Some(Self::Crawl)
        } else if step.starts_with("digest") {
            Some(Self::Digest)
        } else if step.starts_with("render") {
            Some(Self::Speak)
        } else if step.starts_with("merge") {
            Some(Self::Mix)
        } else {
            None
        }
    }

    pub fn active_label(self) -> &'static str {
        match self {
            Self::Crawl => "Crawling",
            Self::Digest => "Digesting",
            Self::Speak => "Speaking",
            Self::Mix => "Mixing",
        }
    }

    pub fn color(self) -> gpui::Rgba {
        match self {
            Self::Crawl => gpui::rgb(0x38bdf8),  // sky cyan
            Self::Digest => gpui::rgb(0xc084fc), // electric orchid violet
            Self::Speak => gpui::rgb(0xf472b6),  // vivid rose magenta (pops against green node)
            Self::Mix => gpui::rgb(0xfbbf24),    // warm amber gold
        }
    }

    pub fn note_icon(self) -> &'static str {
        match self {
            Self::Crawl => "note-eighth",
            Self::Digest => "note-quarter",
            Self::Speak => "note-beamed",
            Self::Mix => "note-whole",
        }
    }
}

/// One-shot wire flash from Inductor → Worker when a job is assigned.
#[derive(Debug, Clone)]
pub struct WireFlash {
    pub worker_alias: String,
    pub stage: TaskStage,
    pub started_at: Instant,
}

/// Musical note flying from Worker → Inductor when a job finishes or fails.
#[derive(Debug, Clone)]
pub struct FlyingNote {
    pub worker_alias: String,
    pub icon: &'static str,
    pub color: gpui::Rgba,
    pub started_at: Instant,
    pub arrived: bool,
}

/// Client-side Fleet visual animation state (60fps only while active).
#[derive(Debug, Default)]
pub struct FleetAnimState {
    pub wire_flashes: Vec<WireFlash>,
    pub flying_notes: Vec<FlyingNote>,
    pub worker_squash: BTreeMap<String, Instant>,
    pub inductor_squash: Option<Instant>,
}

impl FleetAnimState {
    pub const FLASH_SECS: f32 = 0.45;
    pub const NOTE_SECS: f32 = 0.72;
    pub const SQUASH_SECS: f32 = 0.24;

    pub fn trigger_assign(&mut self, worker_alias: String, stage: TaskStage) {
        self.wire_flashes.push(WireFlash {
            worker_alias,
            stage,
            started_at: Instant::now(),
        });
        if self.wire_flashes.len() > 24 {
            self.wire_flashes.remove(0);
        }
    }

    pub fn trigger_finish(&mut self, worker_alias: String, stage: Option<TaskStage>, is_error: bool) {
        let now = Instant::now();
        self.worker_squash.insert(worker_alias.clone(), now);
        let (icon, color) = if is_error {
            ("note-rest", gpui::rgb(0xf87171))
        } else {
            let st = stage.unwrap_or(TaskStage::Digest);
            (st.note_icon(), gpui::rgb(0xffffff))
        };
        self.flying_notes.push(FlyingNote {
            worker_alias,
            icon,
            color,
            started_at: now,
            arrived: false,
        });
        if self.flying_notes.len() > 24 {
            self.flying_notes.remove(0);
        }
    }

    /// Advances active animations and returns `true` if another frame should paint.
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        self.wire_flashes
            .retain(|f| now.duration_since(f.started_at).as_secs_f32() < Self::FLASH_SECS);
        for note in &mut self.flying_notes {
            let t = now.duration_since(note.started_at).as_secs_f32() / Self::NOTE_SECS;
            if t >= 1.0 && !note.arrived {
                note.arrived = true;
                self.inductor_squash = Some(now);
            }
        }
        self.flying_notes
            .retain(|n| now.duration_since(n.started_at).as_secs_f32() < Self::NOTE_SECS);
        self.worker_squash
            .retain(|_, t| now.duration_since(*t).as_secs_f32() < Self::SQUASH_SECS);
        if let Some(t) = self.inductor_squash {
            if now.duration_since(t).as_secs_f32() >= Self::SQUASH_SECS {
                self.inductor_squash = None;
            }
        }
        self.is_active()
    }

    pub fn is_active(&self) -> bool {
        !self.wire_flashes.is_empty()
            || !self.flying_notes.is_empty()
            || !self.worker_squash.is_empty()
            || self.inductor_squash.is_some()
    }
}

/// Transient per-worker visual state shown directly on its Fleet node tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerVisualState {
    Provisioning,
    Failed,
}

/// Active inline picker in Cast Studio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CastPicker {
    Voice { character_id: String },
    Merge { from_id: String },
}

/// Live workspace snapshot synced from its Inductor (or empty when detached).
#[derive(Debug, Clone, Default)]
pub struct WorkspaceSnapshot {
    pub run_state: String,
    pub inductor_online: bool,
    pub inductor_connecting: bool,
    pub inductor_url: Option<String>,
    pub inductor_version: Option<String>,
    pub join_info: Option<JoinInfo>,
    pub workers: Vec<WorkerSummary>,
    pub configured_workers: Vec<ConfiguredWorker>,
    pub worker_states: std::collections::BTreeMap<String, WorkerVisualState>,
    pub worker_active_stage: std::collections::BTreeMap<String, TaskStage>,
    pub chapter_active_stage: std::collections::BTreeMap<usize, TaskStage>,
    pub chapter_failures: std::collections::BTreeMap<usize, String>,
    pub chapters: Vec<ChapterSummary>,
    pub characters: Vec<CharacterSummary>,
    pub voices: Vec<String>,
    pub scripts: Vec<ScriptEntry>,
    pub segments: Option<SegmentPage>,
    pub pending_impact: Option<(String, ImpactPreview)>,
    pub logs: Vec<LogRecord>,
    pub packs: Vec<CatalogEntry>,
    pub live_packs: Vec<CatalogEntry>,
    pub stale_notice: Option<String>,
    pub stale_ignored: bool,
}

impl WorkspaceSnapshot {
    pub fn is_running(&self) -> bool {
        self.inductor_online && self.run_state == "running"
    }

    pub fn active_worker_count(&self) -> usize {
        self.workers.iter().filter(|w| w.online).count()
    }

    /// Single source of truth for a chapter's 1-state pill label & color.
    pub fn chapter_status(&self, ch: &ChapterSummary) -> (&'static str, gpui::Rgba) {
        if let Some(st) = self.chapter_active_stage.get(&ch.ordinal).copied() {
            (st.active_label(), crate::theme::status_warn())
        } else if self.chapter_failures.contains_key(&ch.ordinal) {
            ("Failed", crate::theme::status_err())
        } else if ch.mixed {
            ("Done", crate::theme::status_ok())
        } else if ch.spoken {
            ("Spoken", crate::theme::text_secondary())
        } else if ch.digested {
            ("Digested", crate::theme::text_secondary())
        } else if ch.crawled {
            ("Crawled", crate::theme::text_secondary())
        } else {
            ("Pending", crate::theme::text_muted())
        }
    }

    pub fn status_label(&self) -> &'static str {
        if !self.inductor_online {
            return "Offline";
        }
        match self.run_state.as_str() {
            "running" => "Running",
            "paused" => "Paused",
            "stopping" => "Stopping",
            _ => "Idle",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_status_label_reflects_online_and_state() {
        let mut s = WorkspaceSnapshot::default();
        assert_eq!(s.status_label(), "Offline");
        s.inductor_online = true;
        s.run_state = "running".to_owned();
        assert_eq!(s.status_label(), "Running");
        assert!(s.is_running());
        s.run_state = "paused".to_owned();
        assert_eq!(s.status_label(), "Paused");
        assert!(!s.is_running());
    }
}
