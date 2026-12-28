//! Shared UI state types for the Storycast 3-pane obsidian studio.

use crate::client::{
    ChapterComposition, ChapterSummary, CharacterSummary, ImpactPreview, JoinInfo, ScriptEntry,
    SegmentPage, VoiceInfo,
};
use bm_protocol::{CatalogEntry, ConfiguredWorker, LogRecord, PreflightReport, WorkerSummary};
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

/// One-shot wire flash from Conductor → Worker when a job is assigned.
#[derive(Debug, Clone)]
pub struct WireFlash {
    pub worker_alias: String,
    pub stage: TaskStage,
    pub started_at: Instant,
}

/// Musical note flying from Worker → Conductor when a job finishes or fails.
#[derive(Debug, Clone)]
pub struct FlyingNote {
    pub worker_alias: String,
    pub icon: &'static str,
    pub color: gpui::Rgba,
    pub started_at: Instant,
    pub arrived: bool,
}

/// Smooth orbiting gradient ring state per worker (clamped 0..=1, removed at 0).
#[derive(Debug, Clone, Copy)]
pub struct RingAnim {
    pub intensity: f32,
    pub color: gpui::Rgba,
}

/// Client-side Fleet visual animation state (60fps only while active).
#[derive(Debug, Default)]
pub struct FleetAnimState {
    pub wire_flashes: Vec<WireFlash>,
    pub flying_notes: Vec<FlyingNote>,
    pub worker_squash: BTreeMap<String, Instant>,
    pub conductor_squash: Option<Instant>,
    pub node_colors: BTreeMap<String, gpui::Rgba>,
    pub ring_states: BTreeMap<String, RingAnim>,
    last_tick: Option<Instant>,
    color_blending: bool,
}

impl FleetAnimState {
    pub const FLASH_SECS: f32 = 0.45;
    pub const NOTE_SECS: f32 = 0.72;
    pub const SQUASH_SECS: f32 = 0.24;
    pub const CONDUCTOR_KEY: &'static str = "__conductor__";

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

    /// Returns the blended node fill color, falling back to `target` on first paint.
    pub fn blended_color(&self, key: &str, target: gpui::Rgba) -> gpui::Rgba {
        self.node_colors.get(key).copied().unwrap_or(target)
    }

    /// Returns the active gradient ring `(color, intensity)` only when `intensity > 0`.
    pub fn ring_for(&self, alias: &str) -> Option<(gpui::Rgba, f32)> {
        self.ring_states
            .get(alias)
            .filter(|r| r.intensity > 0.001)
            .map(|r| (r.color, r.intensity.clamp(0.0, 1.0)))
    }

    /// Advances active animations and smooth color/ring transitions; returns `true` if another frame should paint.
    pub fn tick(&mut self, snap: &WorkspaceSnapshot, starting_conductor: bool) -> bool {
        let now = Instant::now();
        let dt = self
            .last_tick
            .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.001, 0.05))
            .unwrap_or(0.016);
        self.last_tick = Some(now);

        self.wire_flashes
            .retain(|f| now.duration_since(f.started_at).as_secs_f32() < Self::FLASH_SECS);
        for note in &mut self.flying_notes {
            let t = now.duration_since(note.started_at).as_secs_f32() / Self::NOTE_SECS;
            if t >= 1.0 && !note.arrived {
                note.arrived = true;
                self.conductor_squash = Some(now);
            }
        }
        self.flying_notes
            .retain(|n| now.duration_since(n.started_at).as_secs_f32() < Self::NOTE_SECS);
        self.worker_squash
            .retain(|_, t| now.duration_since(*t).as_secs_f32() < Self::SQUASH_SECS);
        if let Some(t) = self.conductor_squash {
            if now.duration_since(t).as_secs_f32() >= Self::SQUASH_SECS {
                self.conductor_squash = None;
            }
        }

        // Smoothly blend node fill colors toward their current state targets.
        let blend_alpha = 1.0 - (-dt * 11.0).exp();
        let mut any_color_moving = false;
        let conductor_target = snap.conductor_target_color(starting_conductor);
        if step_color(&mut self.node_colors, Self::CONDUCTOR_KEY, conductor_target, blend_alpha) {
            any_color_moving = true;
        }
        let mut seen_aliases: Vec<String> = Vec::new();
        for w in &snap.workers {
            seen_aliases.push(w.alias.clone());
            let target = snap.live_worker_target_color(w);
            if step_color(&mut self.node_colors, &w.alias, target, blend_alpha) {
                any_color_moving = true;
            }
        }
        for cw in &snap.configured_workers {
            if !seen_aliases.iter().any(|a| a == &cw.alias) {
                seen_aliases.push(cw.alias.clone());
                let target = snap.offline_worker_target_color(&cw.alias);
                if step_color(&mut self.node_colors, &cw.alias, target, blend_alpha) {
                    any_color_moving = true;
                }
            }
        }
        self.color_blending = any_color_moving;

        // Ramp orbiting ring intensity smoothly between 0 and 1; drop at 0 to save memory.
        for (alias, stage) in &snap.worker_active_stage {
            let target_col = stage.color();
            let entry = self.ring_states.entry(alias.clone()).or_insert(RingAnim {
                intensity: 0.0,
                color: target_col,
            });
            entry.intensity = (entry.intensity + dt / 0.24).clamp(0.0, 1.0);
            entry.color = lerp_rgba(entry.color, target_col, blend_alpha);
        }
        for (alias, ring) in &mut self.ring_states {
            if !snap.worker_active_stage.contains_key(alias) {
                ring.intensity = (ring.intensity - dt / 0.32).clamp(0.0, 1.0);
            }
        }
        self.ring_states.retain(|_, r| r.intensity > 0.001);

        self.is_active()
    }

    pub fn is_active(&self) -> bool {
        !self.wire_flashes.is_empty()
            || !self.flying_notes.is_empty()
            || !self.worker_squash.is_empty()
            || self.conductor_squash.is_some()
            || self.color_blending
            || !self.ring_states.is_empty()
    }
}

fn lerp_rgba(a: gpui::Rgba, b: gpui::Rgba, t: f32) -> gpui::Rgba {
    let t = t.clamp(0.0, 1.0);
    gpui::Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

fn step_color(
    map: &mut BTreeMap<String, gpui::Rgba>,
    key: &str,
    target: gpui::Rgba,
    alpha: f32,
) -> bool {
    let Some(cur) = map.get_mut(key) else {
        map.insert(key.to_owned(), target);
        return false;
    };
    let max_diff = (cur.r - target.r)
        .abs()
        .max((cur.g - target.g).abs())
        .max((cur.b - target.b).abs())
        .max((cur.a - target.a).abs());
    if max_diff < 0.003 {
        *cur = target;
        false
    } else {
        *cur = lerp_rgba(*cur, target, alpha);
        true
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
    Voice {
        character_id: String,
        selected: Option<String>,
    },
    Merge { from_id: String },
}

/// Live workspace snapshot synced from its Conductor (or empty when detached).
#[derive(Debug, Clone, Default)]
pub struct WorkspaceSnapshot {
    pub settings: serde_json::Value,
    pub run_state: String,
    pub conductor_online: bool,
    pub conductor_connecting: bool,
    pub conductor_planning: bool,
    pub conductor_url: Option<String>,
    pub conductor_version: Option<String>,
    pub join_info: Option<JoinInfo>,
    pub workers: Vec<WorkerSummary>,
    pub configured_workers: Vec<ConfiguredWorker>,
    pub worker_states: std::collections::BTreeMap<String, WorkerVisualState>,
    pub worker_active_stage: std::collections::BTreeMap<String, TaskStage>,
    pub worker_active_counts: std::collections::BTreeMap<String, usize>,
    pub chapter_active_stage: std::collections::BTreeMap<usize, TaskStage>,
    pub chapter_active_counts: std::collections::BTreeMap<usize, usize>,
    pub chapter_failures: std::collections::BTreeMap<usize, String>,
    pub retrying_chapters: std::collections::BTreeSet<usize>,
    pub chapter_retry_errors: BTreeMap<usize, String>,
    pub last_error: Option<String>,
    pub chapters: Vec<ChapterSummary>,
    pub characters: Vec<CharacterSummary>,
    pub voices: Vec<VoiceInfo>,
    pub scripts: Vec<ScriptEntry>,
    pub segments: Option<SegmentPage>,
    pub chapter_composition: Option<ChapterComposition>,
    pub audition_line: Option<String>,
    pub pending_impact: Option<(String, ImpactPreview)>,
    pub logs: Vec<LogRecord>,
    pub packs: Vec<CatalogEntry>,
    pub live_packs: Vec<CatalogEntry>,
    pub preflight: Option<PreflightReport>,
    pub stale_notice: Option<String>,
    pub stale_ignored: bool,
    pub bm_missing: bool,
    pub bm_downloading: bool,
    pub bm_missing_msg: Option<String>,
}

impl WorkspaceSnapshot {
    pub fn is_running(&self) -> bool {
        self.conductor_online && self.run_state == "running"
    }

    pub fn active_worker_count(&self) -> usize {
        self.workers.iter().filter(|w| w.online).count()
    }

    /// Target fill color for the Conductor node (yellow while loading/planning,
    /// blue while idle/waiting, green while actively orchestrating tasks).
    pub fn conductor_target_color(&self, starting_conductor: bool) -> gpui::Rgba {
        if starting_conductor
            || self.conductor_connecting
            || self.conductor_planning
            || self.run_state == "stopping"
        {
            crate::theme::status_warn()
        } else if !self.conductor_online {
            crate::theme::bg_surface()
        } else if self.is_running()
            && (!self.worker_active_stage.is_empty()
                || self.workers.iter().any(|w| w.online && w.active_jobs > 0))
        {
            crate::theme::status_ok()
        } else {
            crate::theme::accent()
        }
    }

    /// Target fill color for a live/standby worker node (blue when waiting for work,
    /// green when actively running a job, yellow when draining, navy when standby).
    pub fn live_worker_target_color(&self, w: &WorkerSummary) -> gpui::Rgba {
        if !w.online {
            gpui::rgb(0x1b2636)
        } else if w.draining {
            crate::theme::status_warn()
        } else if self.worker_active_stage.contains_key(&w.alias) || w.active_jobs > 0 {
            crate::theme::status_ok()
        } else {
            crate::theme::accent()
        }
    }

    /// Target fill color for an offline saved worker node.
    pub fn offline_worker_target_color(&self, alias: &str) -> gpui::Rgba {
        match self.worker_states.get(alias).copied() {
            Some(WorkerVisualState::Provisioning) => crate::theme::status_warn(),
            Some(WorkerVisualState::Failed) => crate::theme::status_err(),
            None => crate::theme::bg_surface(),
        }
    }

    pub fn chapter_is_failed(&self, ch: &ChapterSummary) -> bool {
        self.chapter_failures.contains_key(&ch.ordinal) || ch.failed_takes > 0
    }

    /// Single source of truth for a chapter's 1-state pill label & color.
    pub fn chapter_status(&self, ch: &ChapterSummary) -> (String, gpui::Rgba) {
        if self.retrying_chapters.contains(&ch.ordinal) {
            return ("Retrying".to_owned(), crate::theme::status_warn());
        }
        if let Some(st) = self.chapter_active_stage.get(&ch.ordinal).copied() {
            if ch.total_takes > 0 && ch.spoken_takes < ch.total_takes && !ch.mixed {
                return (
                    format!("Speaking {}/{}", ch.spoken_takes, ch.total_takes),
                    crate::theme::status_warn(),
                );
            }
            return (st.active_label().to_owned(), crate::theme::status_warn());
        }
        if self.chapter_is_failed(ch) {
            let label = if ch.failed_takes > 1 {
                format!("Failed ({})", ch.failed_takes)
            } else {
                "Failed".to_owned()
            };
            return (label, crate::theme::status_err());
        }
        if ch.mixed && !ch.stale_audio && ch.stale_takes == 0 {
            return ("Done".to_owned(), crate::theme::status_ok());
        }
        if ch.stale_audio {
            return ("Stale mix".to_owned(), crate::theme::status_warn());
        }
        if ch.total_takes > 0 && ch.stale_takes > 0 {
            let label = if ch.spoken_takes < ch.total_takes {
                format!(
                    "{}/{} takes · {} stale",
                    ch.spoken_takes, ch.total_takes, ch.stale_takes
                )
            } else {
                format!("{} stale take(s)", ch.stale_takes)
            };
            return (label, crate::theme::status_warn());
        }
        if ch.total_takes > 0 && ch.spoken_takes < ch.total_takes {
            return (
                format!("{}/{} takes", ch.spoken_takes, ch.total_takes),
                crate::theme::text_secondary(),
            );
        }
        if ch.spoken {
            ("Spoken".to_owned(), crate::theme::text_secondary())
        } else if ch.digested {
            ("Digested".to_owned(), crate::theme::text_secondary())
        } else if ch.crawled {
            ("Crawled".to_owned(), crate::theme::text_secondary())
        } else {
            ("Pending".to_owned(), crate::theme::text_muted())
        }
    }

    pub fn status_label(&self) -> &'static str {
        if !self.conductor_online {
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
        s.conductor_online = true;
        s.run_state = "running".to_owned();
        assert_eq!(s.status_label(), "Running");
        assert!(s.is_running());
        s.run_state = "paused".to_owned();
        assert_eq!(s.status_label(), "Paused");
        assert!(!s.is_running());
    }

    fn chapter(ordinal: usize) -> ChapterSummary {
        ChapterSummary {
            id: format!("ch-{ordinal}"),
            ordinal,
            title: String::new(),
            group: None,
            crawled: false,
            digested: false,
            spoken: false,
            mixed: false,
            total_takes: 0,
            spoken_takes: 0,
            stale_takes: 0,
            stale_audio: false,
            failed_takes: 0,
            active_jobs: 0,
            active_step: None,
            audio_hash: None,
            duration: None,
            status: String::new(),
            failed_step: None,
            failed_reason: None,
        }
    }

    #[test]
    fn chapter_status_reports_failed_takes_honestly() {
        let s = WorkspaceSnapshot::default();
        let mut ch = chapter(1);
        ch.failed_takes = 1;
        assert_eq!(s.chapter_status(&ch).0, "Failed");
        ch.failed_takes = 3;
        assert_eq!(s.chapter_status(&ch).0, "Failed (3)");
        ch.failed_takes = 1;
        ch.mixed = true;
        ch.spoken = true;
        assert_eq!(s.chapter_status(&ch).0, "Failed");
    }

    #[test]
    fn chapter_status_scales_with_take_progress() {
        let mut s = WorkspaceSnapshot::default();
        let mut ch = chapter(2);
        ch.total_takes = 5;
        ch.spoken_takes = 3;
        ch.spoken = true;
        assert_eq!(s.chapter_status(&ch).0, "3/5 takes");

        s.chapter_active_stage.insert(2, TaskStage::Speak);
        assert_eq!(s.chapter_status(&ch).0, "Speaking 3/5");

        s.chapter_active_stage.clear();
        ch.spoken_takes = 5;
        assert_eq!(s.chapter_status(&ch).0, "Spoken");

        ch.mixed = true;
        assert_eq!(s.chapter_status(&ch).0, "Done");
    }
}
