//! Shared UI state types for the Storycast 3-pane obsidian studio.

use crate::client::ChapterSummary;
use bm_protocol::{CatalogEntry, LogRecord, WorkerSummary};

/// Active main-stage view in the center canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CenterView {
    #[default]
    Fleet,
    Pipeline,
    Scripts,
    Packs,
    Settings,
}

impl CenterView {
    pub fn label(self) -> &'static str {
        match self {
            CenterView::Fleet => "Fleet",
            CenterView::Pipeline => "Pipeline",
            CenterView::Scripts => "Scripts",
            CenterView::Packs => "Packs",
            CenterView::Settings => "Settings",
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
    pub logs: Vec<LogRecord>,
    pub packs: Vec<CatalogEntry>,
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
