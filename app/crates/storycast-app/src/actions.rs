//! Control-plane actions, live SSE subscription, and shared async helpers for `StorycastApp`.

mod cast;
mod conductor;
mod preflight;
mod remote;
mod settings;
mod snapshot;
mod types;
mod workers;

pub(crate) use types::*;

use super::*;
use bm_protocol::{ControlEvent, WorkspaceDescriptor};
use std::future::Future;

impl StorycastApp {
    /// Resolves the active Conductor client (remote or local lock) and spawns an async task.
    /// Returns `false` if no active client is available.
    pub(super) fn spawn_conductor_task<F, Fut>(&self, f: F) -> bool
    where
        F: FnOnce(ConductorClient, tokio::sync::mpsc::UnboundedSender<UiUpdate>) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let client = if let Some(client) = self.remote_client.clone() {
            client
        } else {
            let Some(ws) = self.active_workspace.as_ref() else {
                return false;
            };
            let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
                return false;
            };
            let Ok(client) = ConductorClient::from_lock(&lock) else {
                return false;
            };
            client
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
        let started = self.spawn_conductor_task(move |client, tx| async move {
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

    pub(crate) fn drain_sse_events(&mut self) -> bool {
        let Some(rx) = self.sse_rx.as_mut() else {
            return false;
        };
        let mut changed = false;
        let mut disconnected = false;
        let mut should_refresh = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    changed = true;
                    match ev {
                        ControlEvent::RunState { state } => {
                            if state != "running" {
                                self.snapshot.conductor_planning = false;
                                self.snapshot.worker_active_stage.clear();
                                self.snapshot.worker_active_counts.clear();
                                self.snapshot.chapter_active_stage.clear();
                                self.snapshot.chapter_active_counts.clear();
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
                                    *self
                                        .snapshot
                                        .worker_active_counts
                                        .entry(alias.clone())
                                        .or_insert(0) += 1;
                                    self.snapshot.worker_active_stage.insert(alias.clone(), st);
                                    self.fleet_anim.trigger_assign(alias.clone(), st);
                                }
                                if let (Some(ord), Some(st)) = (ch_ord, stage) {
                                    *self
                                        .snapshot
                                        .chapter_active_counts
                                        .entry(ord)
                                        .or_insert(0) += 1;
                                    self.snapshot.chapter_active_stage.insert(ord, st);
                                    self.snapshot.retrying_chapters.remove(&ord);
                                }
                                continue;
                            } else if rec.kind == "job.ok" || rec.kind == "job.jump" {
                                if let Some(alias) = &rec.worker_alias {
                                    let left = self
                                        .snapshot
                                        .worker_active_counts
                                        .get_mut(alias)
                                        .map(|n| {
                                            *n = n.saturating_sub(1);
                                            *n
                                        })
                                        .unwrap_or(0);
                                    if left == 0 {
                                        self.snapshot.worker_active_counts.remove(alias);
                                        self.snapshot.worker_active_stage.remove(alias);
                                    }
                                    self.fleet_anim.trigger_finish(alias.clone(), stage, false);
                                }
                                if let Some(ord) = ch_ord {
                                    let left = self
                                        .snapshot
                                        .chapter_active_counts
                                        .get_mut(&ord)
                                        .map(|n| {
                                            *n = n.saturating_sub(1);
                                            *n
                                        })
                                        .unwrap_or(0);
                                    if left == 0 {
                                        self.snapshot.chapter_active_counts.remove(&ord);
                                        self.snapshot.chapter_active_stage.remove(&ord);
                                    }
                                    self.snapshot.retrying_chapters.remove(&ord);
                                    let mut needs_refresh = false;
                                    if let Some(ch) =
                                        self.snapshot.chapters.iter_mut().find(|c| c.ordinal == ord)
                                    {
                                        match stage {
                                            Some(state::TaskStage::Crawl) => ch.crawled = true,
                                            Some(state::TaskStage::Digest) => ch.digested = true,
                                            Some(state::TaskStage::Speak) => {
                                                let step = rec.step.as_deref();
                                                if step == Some("render.speak") {
                                                    if ch.total_takes > 0 {
                                                        ch.spoken_takes = (ch.spoken_takes + 1)
                                                            .min(ch.total_takes);
                                                        if ch.spoken_takes >= ch.total_takes
                                                            && ch.failed_takes == 0
                                                        {
                                                            ch.spoken = true;
                                                        }
                                                    } else {
                                                        ch.spoken_takes += 1;
                                                        needs_refresh = true;
                                                    }
                                                } else if step == Some("render.lines") {
                                                    needs_refresh = true;
                                                }
                                                if ch.failed_takes > 0
                                                    || self
                                                        .snapshot
                                                        .chapter_failures
                                                        .contains_key(&ord)
                                                {
                                                    needs_refresh = true;
                                                }
                                            }
                                            Some(state::TaskStage::Mix) => {
                                                ch.spoken = true;
                                                ch.mixed = true;
                                                ch.failed_takes = 0;
                                                ch.failed_step = None;
                                                ch.failed_reason = None;
                                                ch.status = "done".to_owned();
                                                self.snapshot.chapter_failures.remove(&ord);
                                                self.snapshot.chapter_retry_errors.remove(&ord);
                                                needs_refresh = true;
                                            }
                                            _ => {}
                                        }
                                    }
                                    if needs_refresh {
                                        should_refresh = true;
                                    }
                                }
                            } else if rec.kind == "job.fail" || rec.kind == "job.stop" {
                                if let Some(alias) = &rec.worker_alias {
                                    let left = self
                                        .snapshot
                                        .worker_active_counts
                                        .get_mut(alias)
                                        .map(|n| {
                                            *n = n.saturating_sub(1);
                                            *n
                                        })
                                        .unwrap_or(0);
                                    if left == 0 {
                                        self.snapshot.worker_active_counts.remove(alias);
                                        self.snapshot.worker_active_stage.remove(alias);
                                    }
                                    self.fleet_anim.trigger_finish(alias.clone(), stage, true);
                                }
                                if let Some(ord) = ch_ord {
                                    let left = self
                                        .snapshot
                                        .chapter_active_counts
                                        .get_mut(&ord)
                                        .map(|n| {
                                            *n = n.saturating_sub(1);
                                            *n
                                        })
                                        .unwrap_or(0);
                                    if left == 0 {
                                        self.snapshot.chapter_active_counts.remove(&ord);
                                        self.snapshot.chapter_active_stage.remove(&ord);
                                    }
                                    self.snapshot.retrying_chapters.remove(&ord);
                                    self.snapshot
                                        .chapter_failures
                                        .insert(ord, rec.message.clone());
                                }
                            } else if rec.kind == "run.plan" || rec.kind == "run.retry" {
                                self.snapshot.conductor_planning = true;
                            } else if rec.kind == "run.plan.ok" || rec.kind == "run.fail" {
                                self.snapshot.conductor_planning = false;
                            } else if rec.kind == "run.done" {
                                self.snapshot.conductor_planning = false;
                                launcher::notify_os("Storycast", &rec.message);
                                should_refresh = true;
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
                            if !summary.online || summary.active_jobs == 0 {
                                self.snapshot.worker_active_counts.remove(&summary.alias);
                                self.snapshot.worker_active_stage.remove(&summary.alias);
                            } else {
                                self.snapshot
                                    .worker_active_counts
                                    .insert(summary.alias.clone(), summary.active_jobs);
                                if let Some(st) = summary
                                    .active_step
                                    .as_deref()
                                    .and_then(state::TaskStage::from_step)
                                {
                                    self.snapshot
                                        .worker_active_stage
                                        .insert(summary.alias.clone(), st);
                                }
                            }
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
                            if let Some(alias) = self
                                .snapshot
                                .workers
                                .iter()
                                .find(|w| w.worker_id == worker_id)
                                .map(|w| w.alias.clone())
                            {
                                self.snapshot.worker_active_counts.remove(&alias);
                                self.snapshot.worker_active_stage.remove(&alias);
                            }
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
        if should_refresh {
            self.refresh_from_lock();
        }
        changed
    }

    pub(crate) fn set_status(&mut self, tone: StatusTone, msg: impl Into<String>) {
        let message = msg.into();
        if tone == StatusTone::Error {
            self.snapshot.last_error = Some(message.clone());
        }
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
            conductor_id: None,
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
                UiUpdate::ChaptersError { epoch, msg } => {
                    if epoch == self.refresh_epoch && !self.is_cutting_connection() {
                        self.set_status(StatusTone::Error, msg);
                    }
                }
                UiUpdate::ProvisionFailed { alias, msg } => {
                    self.snapshot
                        .worker_states
                        .insert(alias, state::WorkerVisualState::Failed);
                    self.set_status(StatusTone::Error, msg);
                }
                UiUpdate::RetryFinished(ordinal) => {
                    self.snapshot.chapter_retry_errors.remove(&ordinal);
                }
                UiUpdate::RetryFailed { ordinal, msg } => {
                    self.snapshot.retrying_chapters.remove(&ordinal);
                    self.snapshot
                        .chapter_retry_errors
                        .insert(ordinal, msg.clone());
                    self.set_status(StatusTone::Error, msg);
                    self.refresh_from_lock();
                }
                UiUpdate::RefreshConfigured => self.refresh_from_lock(),
                UiUpdate::SnapshotLoaded(data) => self.apply_fetched_snapshot(*data),
                UiUpdate::PreflightLoaded(report) => {
                    self.snapshot.preflight = Some(report);
                }
                UiUpdate::PackInstalled { kind, id } => {
                    self.set_status(
                        StatusTone::Ok,
                        format!("Installed {} pack {id}.", kind.as_str()),
                    );
                    self.refresh_from_lock();
                    self.fetch_preflight();
                }
                UiUpdate::SettingsSaved(settings) => {
                    self.snapshot.settings = settings;
                    self.ws_form.sync(&self.snapshot.settings);
                    self.set_status(StatusTone::Ok, "Workspace settings saved.");
                    self.fetch_preflight();
                }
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
                UiUpdate::RemoteConnected {
                    from_modal,
                    entry,
                    client,
                    tunnel,
                } => {
                    if !from_modal || self.remote_form.connecting {
                        self.remote_form.connecting = false;
                        self.attach_remote(entry, client, tunnel);
                    }
                }
                UiUpdate::RemoteOffline { from_modal, entry } => {
                    if !from_modal || self.remote_form.connecting {
                        self.remote_form.connecting = false;
                        self.attach_remote_offline(entry);
                    }
                }
                UiUpdate::RemoteConnectFailed { from_modal, msg } => {
                    if from_modal {
                        self.remote_form.connecting = false;
                        self.remote_form.error = Some(msg.clone());
                    } else {
                        self.snapshot.conductor_connecting = false;
                    }
                    self.set_status(StatusTone::Error, format!("Remote connect failed: {msg}"));
                }
                UiUpdate::RemoteWorkspacesFound { host, entries } => {
                    self.remote_form.searching = false;
                    if self.remote_form.ssh_host.trim() == host {
                        self.remote_form.discovered = entries;
                    }
                }
                UiUpdate::RemoteWorkspacesFailed { host, msg } => {
                    self.remote_form.searching = false;
                    if self.remote_form.ssh_host.trim() == host {
                        self.remote_form.error = Some(msg);
                    }
                }
                UiUpdate::RemoteBmMissing { from_modal, entry } => {
                    if from_modal {
                        self.remote_form.connecting = false;
                    }
                    self.snapshot.conductor_connecting = false;
                    let host = entry
                        .ssh_host
                        .clone()
                        .filter(|h| !h.trim().is_empty())
                        .unwrap_or_else(|| entry.name.clone());
                    self.snapshot.bm_missing = true;
                    self.snapshot.bm_missing_msg = Some(format!(
                        "bm is not installed on {host} — needed to run the conductor or worker."
                    ));
                    self.set_status(
                        StatusTone::Error,
                        format!("bm is not installed on {host} — click Download bm."),
                    );
                }
                UiUpdate::BmInstallDone { msg } => {
                    self.snapshot.bm_missing = false;
                    self.snapshot.bm_downloading = false;
                    self.snapshot.bm_missing_msg = None;
                    self.set_status(
                        StatusTone::Ok,
                        format!("bm installed — click Start to launch. {msg}"),
                    );
                }
                UiUpdate::BmInstallFailed { msg } => {
                    self.snapshot.bm_downloading = false;
                    self.set_status(StatusTone::Error, format!("bm download failed: {msg}"));
                }
            }
        }
        changed
    }

    pub(crate) fn clear_bm_missing(&mut self) {
        self.snapshot.bm_missing = false;
        self.snapshot.bm_downloading = false;
        self.snapshot.bm_missing_msg = None;
    }

    pub(crate) fn is_cutting_connection(&self) -> bool {
        if self.snapshot.run_state == "stopping" {
            return true;
        }
        if self.remote_client.is_some() {
            return false;
        }
        self.active_workspace.as_ref().is_none_or(|ws| {
            !matches!(launcher::inspect_lock(&ws.dir), LockStatus::Running(_))
        })
    }

    pub(crate) fn activate_workspace(&mut self, entry: RecentWorkspace) {
        if self
            .active_workspace
            .as_ref()
            .is_some_and(|cur| cur.descriptor_path == entry.descriptor_path)
        {
            return;
        }
        self.clear_active_remote();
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
            self.ws_form = ui::settings::WorkspaceSettingsForm::default();
            self.ws_form.sync(&self.snapshot.settings);
            self.workspace_loading = false;
            self.loading_step = None;
        } else {
            self.snapshot = WorkspaceSnapshot::default();
            self.selected_entity = None;
            self.selected_character_id = None;
            self.workspace_loading = true;
            self.loading_step = Some("Checking workspace…".to_owned());
            self.ws_form = ui::settings::WorkspaceSettingsForm::default();
        }
        self.active_workspace = Some(entry);
        self.clear_bm_missing();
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
