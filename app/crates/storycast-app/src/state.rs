//! Shared UI state types for the Storycast 3-pane obsidian studio.

use crate::client::{ChapterSummary, CharacterSummary, ImpactPreview, SegmentPage};
use bm_protocol::{CatalogEntry, LogRecord, WorkerSummary};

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
            CenterView::Pipeline => "Pipeline",
            CenterView::Cast => "Cast",
            CenterView::Scripts => "Scripts",
            CenterView::Packs => "Packs",
            CenterView::Settings => "Settings",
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
    Logs,
}

impl InspectorTab {
    pub fn label(self) -> &'static str {
        match self {
            InspectorTab::Inductor => "Inductor",
            InspectorTab::Worker => "Worker",
            InspectorTab::Logs => "Logs",
        }
    }
}

/// Live workspace snapshot synced from its Inductor (or empty when detached).
#[derive(Debug, Clone, Default)]
pub struct WorkspaceSnapshot {
    pub run_state: String,
    pub inductor_online: bool,
    pub inductor_url: Option<String>,
    pub inductor_version: Option<String>,
    pub workers: Vec<WorkerSummary>,
    pub chapters: Vec<ChapterSummary>,
    pub characters: Vec<CharacterSummary>,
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

    pub fn selected_worker<'a>(&'a self, worker_id: Option<&str>) -> Option<&'a WorkerSummary> {
        let id = worker_id?;
        self.workers.iter().find(|w| w.worker_id == id)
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
