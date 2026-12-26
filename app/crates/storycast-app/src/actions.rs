//! Control-plane actions, live SSE subscription, and shared async helpers for `StorycastApp`.

mod cast;
mod inductor;
mod workers;

use super::*;
use bm_protocol::{ControlEvent, WorkspaceDescriptor};
use std::future::Future;

/// Severity tone for client-side log messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusTone {
    Info,
    Working,
    Ok,
    Error,
}

/// Full snapshot fetched off the UI thread.
pub(crate) struct FetchedSnapshot {
    pub epoch: u64,
    pub workers_seq: u64,
    pub health: Option<bm_protocol::HealthResponse>,
    pub join_info: Option<crate::client::JoinInfo>,
    pub workers: Vec<bm_protocol::WorkerSummary>,
    pub configured_workers: Vec<bm_protocol::ConfiguredWorker>,
    pub chapters: Vec<crate::client::ChapterSummary>,
    pub logs: Vec<bm_protocol::LogRecord>,
    pub packs: Vec<bm_protocol::CatalogEntry>,
    pub characters: Vec<crate::client::CharacterSummary>,
    pub voices: Vec<String>,
    pub scripts: Vec<crate::client::ScriptEntry>,
    pub segments: Option<crate::client::SegmentPage>,
    pub url: String,
    pub sse_client: InductorClient,
}

/// Async result delivered back to the GPUI UI thread without blocking.
pub(crate) enum UiUpdate {
    HostTest(ui::add_worker::HostTestState),
    LoadingStep(u64, String),
    Status(StatusTone, String),
    ProvisionFailed {
        alias: String,
        msg: String,
    },
    RetryFinished(usize),
    RefreshConfigured,
    SnapshotLoaded(Box<FetchedSnapshot>),
    RunState(String),
    WorkerUpdated(bm_protocol::WorkerSummary),
    SegmentsLoaded(crate::client::SegmentPage),
    SegmentsAppended(crate::client::SegmentPage),
    ImpactReady {
        label: String,
        op: PendingCastOp,
        impact: crate::client::ImpactPreview,
    },
    CastApplied(String),
    LivePacksLoaded(Vec<bm_protocol::CatalogEntry>),
    AudioReady {
        title: String,
        subtitle: String,
        path: PathBuf,
        duration: Option<std::time::Duration>,
    },
}

/// In-memory cache of a previously opened workspace so switching back is instant.
pub(crate) struct CachedWorkspace {
    snapshot: WorkspaceSnapshot,
    selected_entity: Option<EntityRef>,
    selected_character_id: Option<String>,
}

/// Pending cast mutation confirmed by the user after viewing dry-run impact.
#[derive(Debug, Clone)]
pub(crate) enum PendingCastOp {
    ReplaceVoice { character_id: String, voice: String },
    Merge { from: String, into: String },
}

impl StorycastApp {
    /// Resolves the active workspace's running Inductor client and spawns an async task.
    /// Returns `false` if no workspace or running Inductor lock is available.
    pub(super) fn spawn_inductor_task<F, Fut>(&self, f: F) -> bool
    where
        F: FnOnce(InductorClient, tokio::sync::mpsc::UnboundedSender<UiUpdate>) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let Some(ws) = self.active_workspace.as_ref() else {
            return false;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return false;
        };
        let Ok(client) = InductorClient::from_lock(&lock) else {
            return false;
        };
        let tx = self.ui_tx.clone();
        self.rt.spawn(f(client, tx));
        true
    }

    /// Unified audio playback for any media blob hash (chapter mix or dialogue segment).
    pub(super) fn play_blob_audio(
        &mut self,
        hash: String,
        title: String,
        subtitle: String,
        duration: Option<std::time::Duration>,
        cx: &mut Context<Self>,
    ) {
        let cache_dir = self.config.store_dir.join("cache").join("preview");
        let cached_path = cache_dir.join(format!("{hash}.audio"));
        if cached_path.is_file() {
            self.player
                .load_track(title, subtitle, Some(cached_path), duration);
            cx.notify();
            return;
        }
        self.player
            .load_track(title.clone(), subtitle.clone(), None, duration);
        let started = self.spawn_inductor_task(move |client, tx| async move {
            match client.fetch_media_blob("audio", &hash).await {
                Ok(bytes) => {
                    let _ = std::fs::create_dir_all(&cache_dir);
                    if std::fs::write(&cached_path, &bytes).is_ok() {
                        let _ = tx.send(UiUpdate::AudioReady {
                            title,
                            subtitle,
                            path: cached_path,
                            duration,
                        });
                    }
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Audio fetch failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn refresh_from_lock(&mut self) {
        let Some(ws) = self.active_workspace.clone() else {
            self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
            self.snapshot_in_flight = false;
            self.workspace_loading = false;
            self.loading_step = None;
            self.snapshot = WorkspaceSnapshot::default();
            self.sse_rx = None;
            return;
        };
        match launcher::inspect_lock(&ws.dir) {
            LockStatus::Running(lock) => {
                self.snapshot.inductor_connecting = !self.snapshot.inductor_online;
                if self.snapshot_in_flight {
                    return;
                }
                if let Ok(client) = InductorClient::from_lock(&lock) {
                    let tx = self.ui_tx.clone();
                    let sse_client = client.clone();
                    let selected_char = self.selected_character_id.clone();
                    let epoch = self.refresh_epoch;
                    let workers_seq = self.workers_sse_seq;
                    self.snapshot_in_flight = true;
                    let step_tx = tx.clone();
                    let step = move |msg: &str| {
                        let _ = step_tx.send(UiUpdate::LoadingStep(epoch, msg.to_owned()));
                    };
                    self.rt.spawn(async move {
                        step("Connecting to Conductor…");
                        let health = client.health().await.ok();
                        let join_info = client.join_info().await.ok();
                        step("Reading workers…");
                        let workers = client.workers().await.unwrap_or_default();
                        let configured_workers =
                            client.configured_workers().await.unwrap_or_default();
                        step("Reading chapters…");
                        let chapters = match client.chapters().await {
                            Ok(list) => list,
                            Err(e) => {
                                let _ = tx.send(UiUpdate::Status(
                                    StatusTone::Error,
                                    format!("Failed to read chapters: {e:#}"),
                                ));
                                Vec::new()
                            }
                        };
                        step("Reading logs…");
                        let logs = client
                            .logs(&bm_protocol::LogFilter {
                                limit: Some(200),
                                ..Default::default()
                            })
                            .await
                            .unwrap_or_default();
                        step("Reading packs & scripts…");
                        let packs = client.registry_packs().await.unwrap_or_default();
                        let scripts = client.scripts().await.unwrap_or_default();
                        step("Reading cast…");
                        let characters = client.characters().await.unwrap_or_default();
                        let voices = client.voices().await.unwrap_or_default();
                        let target_cid = selected_char
                            .or_else(|| characters.first().map(|c| c.id.clone()));
                        let segments = match target_cid {
                            Some(cid) => {
                                step("Reading segments…");
                                client.character_segments(&cid, 0, 50).await.ok()
                            }
                            None => None,
                        };
                        let url = client.base_url().to_owned();
                        let _ = tx.send(UiUpdate::SnapshotLoaded(Box::new(FetchedSnapshot {
                            epoch,
                            workers_seq,
                            health,
                            join_info,
                            workers,
                            configured_workers,
                            chapters,
                            logs,
                            packs,
                            characters,
                            voices,
                            scripts,
                            segments,
                            url,
                            sse_client,
                        })));
                    });
                }
            }
            LockStatus::Stale(_) => {
                self.snapshot.inductor_online = false;
                self.snapshot.inductor_connecting = false;
                self.workspace_loading = false;
                self.loading_step = None;
                self.sse_rx = None;
                self.snapshot.stale_notice = Some(
                    "Found a stale .inductor.lock from an exited process. Right-click Inductor or open its details to start."
                        .to_owned(),
                );
            }
            LockStatus::Absent => {
                self.snapshot.inductor_online = false;
                self.snapshot.inductor_connecting = false;
                self.workspace_loading = false;
                self.loading_step = None;
                self.snapshot.inductor_url = None;
                self.sse_rx = None;
                if self.snapshot.packs.is_empty() {
                    self.snapshot.packs = scan_local_store_packs(&self.config.store_dir);
                }
            }
        }
    }

    fn apply_fetched_snapshot(&mut self, data: FetchedSnapshot) {
        self.snapshot_in_flight = false;
        if data.epoch != self.refresh_epoch {
            return;
        }
        self.workspace_loading = false;
        self.loading_step = None;
        self.snapshot.inductor_online = data.health.is_some();
        self.snapshot.inductor_connecting = false;
        self.snapshot.run_state = data
            .health
            .as_ref()
            .map(|h| h.state.clone())
            .unwrap_or_else(|| "offline".to_owned());
        self.snapshot.inductor_version = data.health.map(|h| h.version);
        self.snapshot.inductor_url = Some(data.url);
        self.snapshot.join_info = data.join_info;
        // Preserve newer SSE worker updates when a snapshot started before them.
        if data.workers_seq == self.workers_sse_seq {
            self.snapshot.workers = data.workers;
        }
        self.snapshot.configured_workers = data.configured_workers;
        self.snapshot.chapters = data.chapters;
        self.snapshot.chapter_failures.clear();
        for ch in &self.snapshot.chapters {
            if ch.status == "failed" {
                let step = ch.failed_step.as_deref().unwrap_or("pipeline");
                let why = ch.failed_reason.as_deref().unwrap_or("failed");
                self.snapshot
                    .chapter_failures
                    .insert(ch.ordinal, format!("{step}: {why}"));
            }
        }

        let was_at_bottom = self.is_fleet_log_at_bottom();
        let mut added = 0usize;
        if self.snapshot.logs.is_empty() {
            added = data.logs.len();
            self.snapshot.logs = data.logs;
        } else {
            for rec in data.logs {
                let exists = self.snapshot.logs.iter().any(|existing| {
                    existing.seq == rec.seq
                        && existing.ts == rec.ts
                        && existing.kind == rec.kind
                        && existing.message == rec.message
                });
                if !exists {
                    self.snapshot.logs.push(rec);
                    added += 1;
                }
            }
            if self.snapshot.logs.len() > 500 {
                let drop_n = self.snapshot.logs.len() - 500;
                self.snapshot.logs.drain(..drop_n);
            }
        }
        if added > 0 {
            if was_at_bottom {
                self.fleet_log_scroll.scroll_to_bottom();
                self.fleet_log_unread = 0;
            } else {
                self.fleet_log_unread = self.fleet_log_unread.saturating_add(added);
            }
        }
        self.snapshot.packs = if data.packs.is_empty() {
            scan_local_store_packs(&self.config.store_dir)
        } else {
            data.packs
        };
        self.snapshot.characters = data.characters;
        self.snapshot.voices = data.voices;
        self.snapshot.scripts = data.scripts;
        if let Some(page) = data.segments {
            if self.selected_character_id.is_none() {
                self.selected_character_id = Some(page.character_id.clone());
            }
            self.snapshot.segments = Some(page);
        }
        if self.selected_entity.is_none() {
            self.selected_entity = self
                .snapshot
                .workers
                .first()
                .map(|w| entity::EntityRef::Worker(w.worker_id.clone()));
        }
        if self.selected_character_id.is_none() {
            self.selected_character_id =
                self.snapshot.characters.first().map(|c| c.id.clone());
        }
        if self.snapshot.inductor_online && self.sse_rx.is_none() {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let sse_client = data.sse_client;
            self.rt.spawn(async move {
                let _ = sse_client.subscribe_events(tx).await;
            });
            self.sse_rx = Some(rx);
        }
    }

    pub(crate) fn drain_sse_events(&mut self) -> bool {
        let Some(rx) = self.sse_rx.as_mut() else {
            return false;
        };
        let mut changed = false;
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    changed = true;
                    match ev {
                        ControlEvent::RunState { state } => {
                            if state != "running" {
                                self.snapshot.inductor_planning = false;
                                self.snapshot.worker_active_stage.clear();
                                self.snapshot.chapter_active_stage.clear();
                            }
                            self.snapshot.run_state = state;
                        }
                        ControlEvent::Log(rec) => {
                            let stage =
                                rec.step.as_deref().and_then(state::TaskStage::from_step);
                            let ch_ord = rec
                                .chapter
                                .as_ref()
                                .and_then(|c| c.ordinal)
                                .map(|n| n as usize);

                            if rec.kind == "job.run" {
                                if let (Some(alias), Some(st)) = (&rec.worker_alias, stage) {
                                    self.snapshot.worker_active_stage.insert(alias.clone(), st);
                                    self.fleet_anim.trigger_assign(alias.clone(), st);
                                }
                                if let (Some(ord), Some(st)) = (ch_ord, stage) {
                                    self.snapshot.chapter_active_stage.insert(ord, st);
                                    self.snapshot.chapter_failures.remove(&ord);
                                }
                                continue;
                            } else if rec.kind == "job.ok" || rec.kind == "job.jump" {
                                if let Some(alias) = &rec.worker_alias {
                                    self.snapshot.worker_active_stage.remove(alias);
                                    self.fleet_anim.trigger_finish(alias.clone(), stage, false);
                                }
                                if let Some(ord) = ch_ord {
                                    self.snapshot.chapter_active_stage.remove(&ord);
                                    self.snapshot.chapter_failures.remove(&ord);
                                    if let Some(ch) =
                                        self.snapshot.chapters.iter_mut().find(|c| c.ordinal == ord)
                                    {
                                        match stage {
                                            Some(state::TaskStage::Crawl) => ch.crawled = true,
                                            Some(state::TaskStage::Digest) => ch.digested = true,
                                            Some(state::TaskStage::Speak) => ch.spoken = true,
                                            Some(state::TaskStage::Mix) => {
                                                ch.spoken = true;
                                                ch.mixed = true;
                                            }
                                            None => {}
                                        }
                                    }
                                }
                            } else if rec.kind == "job.fail" || rec.kind == "job.stop" {
                                if let Some(alias) = &rec.worker_alias {
                                    self.snapshot.worker_active_stage.remove(alias);
                                    self.fleet_anim.trigger_finish(alias.clone(), stage, true);
                                }
                                if let Some(ord) = ch_ord {
                                    self.snapshot.chapter_active_stage.remove(&ord);
                                    self.snapshot
                                        .chapter_failures
                                        .insert(ord, rec.message.clone());
                                }
                            } else if rec.kind == "run.plan" || rec.kind == "run.retry" {
                                self.snapshot.inductor_planning = true;
                            } else if rec.kind == "run.plan.ok" || rec.kind == "run.fail" {
                                self.snapshot.inductor_planning = false;
                            } else if rec.kind == "run.done" {
                                self.snapshot.inductor_planning = false;
                                launcher::notify_os("Storycast", &rec.message);
                            }
                            if rec.kind == "worker.provision.start"
                                || rec.kind == "worker.provision.step"
                            {
                                if let Some(alias) = &rec.worker_alias {
                                    self.snapshot.worker_states.insert(
                                        alias.clone(),
                                        state::WorkerVisualState::Provisioning,
                                    );
                                }
                            } else if rec.kind == "worker.provision.ok" {
                                if let Some(alias) = &rec.worker_alias {
                                    if self.snapshot.worker_states.get(alias)
                                        == Some(&state::WorkerVisualState::Provisioning)
                                    {
                                        self.snapshot.worker_states.remove(alias);
                                    }
                                }
                            } else if rec.kind == "worker.provision.fail" {
                                if let Some(alias) = &rec.worker_alias {
                                    self.snapshot.worker_states.insert(
                                        alias.clone(),
                                        state::WorkerVisualState::Failed,
                                    );
                                }
                            }
                            let max_y = f32::from(self.fleet_log_scroll.max_offset().height);
                            let cur_y = -f32::from(self.fleet_log_scroll.offset().y);
                            let was_at_bottom = max_y <= 1.0 || (max_y - cur_y) <= 24.0;
                            self.snapshot.logs.push(rec);
                            if self.snapshot.logs.len() > 500 {
                                let drop_n = self.snapshot.logs.len() - 500;
                                self.snapshot.logs.drain(..drop_n);
                            }
                            if was_at_bottom {
                                self.fleet_log_scroll.scroll_to_bottom();
                                self.fleet_log_unread = 0;
                            } else {
                                self.fleet_log_unread = self.fleet_log_unread.saturating_add(1);
                            }
                        }
                        ControlEvent::WorkerUpdated(summary) => {
                            self.workers_sse_seq = self.workers_sse_seq.wrapping_add(1);
                            self.snapshot.worker_states.remove(&summary.alias);
                            if let Some(slot) = self
                                .snapshot
                                .workers
                                .iter_mut()
                                .find(|w| w.worker_id == summary.worker_id)
                            {
                                *slot = summary;
                            } else {
                                self.selected_entity =
                                    Some(entity::EntityRef::Worker(summary.worker_id.clone()));
                                self.snapshot.workers.push(summary);
                            }
                        }
                        ControlEvent::WorkerLeft { worker_id } => {
                            self.workers_sse_seq = self.workers_sse_seq.wrapping_add(1);
                            self.snapshot.workers.retain(|w| w.worker_id != worker_id);
                        }
                    }
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            self.sse_rx = None;
        }
        changed
    }

    pub(crate) fn set_status(&mut self, tone: StatusTone, msg: impl Into<String>) {
        let message = msg.into();
        if self
            .snapshot
            .logs
            .last()
            .is_some_and(|last| last.message == message)
        {
            return;
        }
        let level = match tone {
            StatusTone::Error => bm_protocol::LogLevel::Error,
            StatusTone::Info | StatusTone::Working | StatusTone::Ok => bm_protocol::LogLevel::Info,
        };
        self.local_log_seq = self.local_log_seq.wrapping_add(1);
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let h = (secs / 3600) % 24;
        let m = (secs / 60) % 60;
        let s = secs % 60;
        let ts = format!("1970-01-01T{h:02}:{m:02}:{s:02}Z");
        let rec = bm_protocol::LogRecord {
            seq: u64::MAX.saturating_sub(self.local_log_seq),
            ts,
            level,
            source: bm_protocol::LogSource::System,
            worker_id: None,
            worker_alias: None,
            inductor_id: None,
            chapter: None,
            step: None,
            unit: None,
            kind: "app.status".to_owned(),
            message,
            meta: serde_json::Value::Null,
        };
        let was_at_bottom = self.is_fleet_log_at_bottom();
        self.snapshot.logs.push(rec);
        if self.snapshot.logs.len() > 500 {
            let drop_n = self.snapshot.logs.len() - 500;
            self.snapshot.logs.drain(..drop_n);
        }
        if was_at_bottom {
            self.fleet_log_scroll.scroll_to_bottom();
            self.fleet_log_unread = 0;
        } else {
            self.fleet_log_unread = self.fleet_log_unread.saturating_add(1);
        }
    }

    pub(crate) fn drain_ui_updates(&mut self) -> bool {
        let mut changed = false;
        while let Ok(upd) = self.ui_rx.try_recv() {
            changed = true;
            match upd {
                UiUpdate::HostTest(state) => self.add_worker.test_state = Some(state),
                UiUpdate::LoadingStep(epoch, msg) => {
                    if epoch == self.refresh_epoch && self.workspace_loading {
                        self.loading_step = Some(msg);
                    }
                }
                UiUpdate::Status(tone, msg) => self.set_status(tone, msg),
                UiUpdate::ProvisionFailed { alias, msg } => {
                    self.snapshot
                        .worker_states
                        .insert(alias, state::WorkerVisualState::Failed);
                    self.set_status(StatusTone::Error, msg);
                }
                UiUpdate::RetryFinished(ordinal) => {
                    self.snapshot.retrying_chapters.remove(&ordinal);
                }
                UiUpdate::RefreshConfigured => self.refresh_from_lock(),
                UiUpdate::SnapshotLoaded(data) => self.apply_fetched_snapshot(*data),
                UiUpdate::RunState(next) => self.snapshot.run_state = next,
                UiUpdate::WorkerUpdated(updated) => {
                    if let Some(slot) = self
                        .snapshot
                        .workers
                        .iter_mut()
                        .find(|w| w.worker_id == updated.worker_id)
                    {
                        *slot = updated;
                    }
                }
                UiUpdate::SegmentsLoaded(page) => {
                    self.snapshot.segments = Some(page);
                }
                UiUpdate::SegmentsAppended(next_page) => {
                    if let Some(cur) = self.snapshot.segments.as_mut() {
                        if cur.character_id == next_page.character_id {
                            cur.items.extend(next_page.items);
                            cur.next_cursor = next_page.next_cursor;
                            cur.total = next_page.total;
                        } else {
                            *cur = next_page;
                        }
                    } else {
                        self.snapshot.segments = Some(next_page);
                    }
                }
                UiUpdate::ImpactReady { label, op, impact } => {
                    self.pending_cast_op = Some(op);
                    self.snapshot.pending_impact = Some((label, impact));
                }
                UiUpdate::CastApplied(msg) => {
                    self.snapshot.pending_impact = None;
                    self.set_status(StatusTone::Ok, msg);
                    self.refresh_from_lock();
                }
                UiUpdate::LivePacksLoaded(list) => {
                    let count = list.len();
                    self.snapshot.live_packs = list;
                    self.pack_source = PackSource::LiveR2;
                    self.set_status(
                        StatusTone::Ok,
                        format!("Loaded {count} pack(s) from live R2 registry."),
                    );
                }
                UiUpdate::AudioReady {
                    title,
                    subtitle,
                    path,
                    duration,
                } => {
                    self.player
                        .load_track(title, subtitle, Some(path), duration);
                }
            }
        }
        changed
    }

    pub(crate) fn activate_workspace(&mut self, entry: RecentWorkspace) {
        if self
            .active_workspace
            .as_ref()
            .is_some_and(|cur| cur.descriptor_path == entry.descriptor_path)
        {
            return;
        }
        if let Some(prev) = self.active_workspace.take() {
            self.workspace_cache.insert(
                prev.descriptor_path,
                CachedWorkspace {
                    snapshot: std::mem::take(&mut self.snapshot),
                    selected_entity: self.selected_entity.take(),
                    selected_character_id: self.selected_character_id.take(),
                },
            );
        }
        self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
        self.snapshot_in_flight = false;
        self.sse_rx = None;
        if let Some(cached) = self.workspace_cache.remove(&entry.descriptor_path) {
            self.snapshot = cached.snapshot;
            self.selected_entity = cached.selected_entity;
            self.selected_character_id = cached.selected_character_id;
            self.workspace_loading = false;
            self.loading_step = None;
        } else {
            self.snapshot = WorkspaceSnapshot::default();
            self.selected_entity = None;
            self.selected_character_id = None;
            self.workspace_loading = true;
            self.loading_step = Some("Checking workspace…".to_owned());
        }
        self.active_workspace = Some(entry);
        self.refresh_from_lock();
    }

    pub(crate) fn open_workspace_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(path) = launcher::pick_storycast_file() else {
            return;
        };
        match WorkspaceDescriptor::read(&path) {
            Ok(desc) => {
                let dir = desc
                    .resolve_local_dir(&path)
                    .unwrap_or_else(|| path.parent().unwrap_or(path.as_path()).to_path_buf());
                let entry = RecentWorkspace {
                    name: desc.name,
                    title: desc.title,
                    descriptor_path: path,
                    dir,
                };
                self.config.add_workspace(entry.clone());
                let _ = self.config.save_default();
                self.activate_workspace(entry);
                self.view = CenterView::Fleet;
            }
            Err(e) => {
                self.set_status(StatusTone::Error, format!("Failed to open .storycast: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn fetch_live_packs(&mut self, cx: &mut Context<Self>) {
        let url = self.config.resolved_config().registry_url;
        let tx = self.ui_tx.clone();
        self.set_status(StatusTone::Working, "Loading live packs…");
        self.rt.spawn(async move {
            match client::fetch_live_registry(&url).await {
                Ok(list) => {
                    let _ = tx.send(UiUpdate::LivePacksLoaded(list));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Live R2 fetch failed (offline?): {e:#}"),
                    ));
                }
            }
        });
        cx.notify();
    }

    pub(crate) fn clear_preview_cache(&mut self, cx: &mut Context<Self>) {
        let cache_dir = self.config.store_dir.join("cache");
        if cache_dir.exists() {
            match std::fs::remove_dir_all(&cache_dir) {
                Ok(()) => {
                    let _ = std::fs::create_dir_all(&cache_dir);
                    self.set_status(StatusTone::Ok, "Preview cache cleared.");
                }
                Err(e) => {
                    self.set_status(StatusTone::Error, format!("Failed to clear cache: {e}"));
                }
            }
        } else {
            self.set_status(StatusTone::Info, "Preview cache is already empty.");
        }
        cx.notify();
    }

    pub(crate) fn open_scripts_in_editor(&mut self, cx: &mut Context<Self>) {
        let target = self
            .active_workspace
            .as_ref()
            .map(|w| w.dir.join("scripts"))
            .unwrap_or_else(|| PathBuf::from("."));
        if let Err(e) = launcher::open_in_editor(&self.config.editor, &target) {
            self.set_status(StatusTone::Error, format!("Could not open editor: {e:#}"));
        }
        cx.notify();
    }
}

fn scan_local_store_packs(store_dir: &std::path::Path) -> Vec<bm_protocol::CatalogEntry> {
    use bm_protocol::{CatalogEntry, PackKind};
    let origins = store_dir.join("origins");
    let dirs = [
        ("voices", PackKind::Voices),
        ("packs", PackKind::Packs),
        ("adapters", PackKind::Adapters),
        ("engines", PackKind::Engines),
    ];
    let mut out = Vec::new();
    for (folder, kind) in dirs {
        let Ok(rd) = std::fs::read_dir(origins.join(folder)) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let item_count = std::fs::read_dir(&path)
                .map(|r| r.filter_map(|e| e.ok()).count() as u64)
                .unwrap_or(0);
            let total_bytes = launcher::dir_size_bytes(&path);
            out.push(CatalogEntry {
                id: format!("{folder}/{name}"),
                name,
                kind,
                version: "local".to_owned(),
                tags: Vec::new(),
                language: None,
                item_count,
                total_bytes,
                manifest_hash: String::new(),
                updated_at: String::new(),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}
