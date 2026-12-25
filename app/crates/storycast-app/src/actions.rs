//! Control-plane actions, live SSE subscription, and workspace opening for `StorycastApp`.

use super::*;
use bm_protocol::{ControlEvent, WorkspaceDescriptor};

/// Pending cast mutation confirmed by the user after viewing dry-run impact.
#[derive(Debug, Clone)]
pub(crate) enum PendingCastOp {
    ReplaceVoice { character_id: String, voice: String },
    Merge { from: String, into: String },
}

impl StorycastApp {
    pub(crate) fn refresh_from_lock(&mut self) {
        let Some(ws) = self.active_workspace.clone() else {
            self.snapshot = WorkspaceSnapshot::default();
            self.sse_rx = None;
            return;
        };
        match launcher::inspect_lock(&ws.dir) {
            LockStatus::Running(lock) => {
                if let Ok(client) = InductorClient::from_lock(&lock) {
                    let rt = self.rt.clone();
                    let sse_client = client.clone();
                    let fetched = rt.block_on(async move {
                        let health = client.health().await.ok();
                        let workers = client.workers().await.unwrap_or_default();
                        let chapters = client.chapters().await.unwrap_or_default();
                        let logs = client
                            .logs(&bm_protocol::LogFilter {
                                limit: Some(80),
                                ..Default::default()
                            })
                            .await
                            .unwrap_or_default();
                        let packs = client.registry_packs().await.unwrap_or_default();
                        let characters = client.characters().await.unwrap_or_default();
                        (
                            health,
                            workers,
                            chapters,
                            logs,
                            packs,
                            characters,
                            client.base_url().to_owned(),
                        )
                    });
                    let (health, workers, chapters, logs, packs, characters, url) = fetched;
                    self.snapshot.inductor_online = health.is_some();
                    self.snapshot.run_state = health
                        .as_ref()
                        .map(|h| h.state.clone())
                        .unwrap_or_else(|| "offline".to_owned());
                    self.snapshot.inductor_version = health.map(|h| h.version);
                    self.snapshot.inductor_url = Some(url);
                    self.snapshot.workers = workers;
                    self.snapshot.chapters = chapters;
                    self.snapshot.logs = logs;
                    self.snapshot.packs = packs;
                    self.snapshot.characters = characters;
                    if self.selected_worker_id.is_none() {
                        self.selected_worker_id =
                            self.snapshot.workers.first().map(|w| w.worker_id.clone());
                    }
                    if self.selected_character_id.is_none() {
                        self.selected_character_id =
                            self.snapshot.characters.first().map(|c| c.id.clone());
                    }
                    self.status_message = None;
                    if self.snapshot.inductor_online && self.sse_rx.is_none() {
                        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                        self.rt.spawn(async move {
                            let _ = sse_client.subscribe_events(tx).await;
                        });
                        self.sse_rx = Some(rx);
                    }
                }
            }
            LockStatus::Stale(_) => {
                self.snapshot.inductor_online = false;
                self.sse_rx = None;
                self.snapshot.stale_notice = Some(
                    "Found a stale .inductor.lock from an exited process. Click Start Local Inductor to recover."
                        .to_owned(),
                );
            }
            LockStatus::Absent => {
                self.snapshot.inductor_online = false;
                self.snapshot.inductor_url = None;
                self.sse_rx = None;
            }
        }
    }

    /// Drains any buffered live SSE events into `self.snapshot`.
    /// Returns `true` if at least one event was applied.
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
                        if self.snapshot.run_state == "running"
                            && (state == "idle" || state == "paused" || state == "stopping")
                        {
                            launcher::notify_os(
                                "Storycast",
                                &format!("Pipeline state changed to {state}"),
                            );
                        }
                        self.snapshot.run_state = state;
                    }
                    ControlEvent::Log(rec) => {
                        if rec.kind == "job.fail" {
                            launcher::notify_os("Storycast — Job Failed", &rec.message);
                        }
                        self.snapshot.logs.push(rec);
                        if self.snapshot.logs.len() > 200 {
                            let drop_n = self.snapshot.logs.len() - 200;
                            self.snapshot.logs.drain(..drop_n);
                        }
                    }
                    ControlEvent::WorkerUpdated(summary) => {
                        if let Some(slot) = self
                            .snapshot
                            .workers
                            .iter_mut()
                            .find(|w| w.worker_id == summary.worker_id)
                        {
                            *slot = summary;
                        } else {
                            self.snapshot.workers.push(summary);
                        }
                    }
                    ControlEvent::WorkerLeft { worker_id } => {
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
                self.active_workspace = Some(entry);
                self.selected_worker_id = None;
                self.selected_character_id = None;
                self.sse_rx = None;
                self.refresh_from_lock();
                self.view = CenterView::Fleet;
            }
            Err(e) => {
                self.status_message = Some(format!("Failed to open .storycast: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn poll_starting_inductor(&mut self) -> bool {
        let Some((mut child, started_at)) = self.starting_inductor.take() else {
            return false;
        };
        let elapsed = started_at.elapsed().as_secs_f32();
        if let Ok(Some(status)) = child.try_wait() {
            self.status_message = Some(format!("Inductor exited ({status})."));
            return true;
        }
        self.refresh_from_lock();
        if self.snapshot.inductor_online {
            self.status_message = None;
            return true;
        }
        if elapsed > 15.0 {
            self.status_message = Some(format!(
                "Starting the inductor · waiting for lock ({elapsed:.0}s)"
            ));
        } else {
            self.status_message = Some(format!("Starting the inductor · {elapsed:.1}s"));
        }
        self.starting_inductor = Some((child, started_at));
        true
    }

    pub(crate) fn start_or_refresh_local(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.inductor_online {
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        let Some(ws) = self.active_workspace.clone() else {
            self.status_message = Some("No workspace open.".to_owned());
            cx.notify();
            return;
        };
        if matches!(launcher::inspect_lock(&ws.dir), LockStatus::Running(_)) {
            self.refresh_from_lock();
            if self.snapshot.inductor_online {
                self.status_message = None;
                cx.notify();
                return;
            }
        }
        let Some(bm_bin) = launcher::find_bm_binary(&self.config.store_dir) else {
            self.status_message = Some("bm binary missing.".to_owned());
            cx.notify();
            return;
        };
        match launcher::spawn_local_inductor(&bm_bin, &self.config.store_dir, &ws.dir) {
            Ok(child) => {
                self.status_message = Some("Starting the inductor.".to_owned());
                self.starting_inductor = Some((child, std::time::Instant::now()));
            }
            Err(e) => {
                self.status_message = Some(format!("Start failed: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn run_inductor_action(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            self.status_message = Some("Inductor is not running.".to_owned());
            cx.notify();
            return;
        };
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let res = self.rt.block_on(async move {
                match action {
                    "resume" => client.resume().await,
                    "pause" => client.pause().await,
                    "stop" => client.stop().await,
                    _ => Ok("idle".to_owned()),
                }
            });
            match res {
                Ok(next) => {
                    self.snapshot.run_state = next;
                    self.refresh_from_lock();
                }
                Err(e) => self.status_message = Some(format!("Action failed: {e:#}")),
            }
        }
        cx.notify();
    }

    pub(crate) fn add_local_worker(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            self.status_message = Some("Inductor is offline.".to_owned());
            cx.notify();
            return;
        };
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let res = self
                .rt
                .block_on(async move { client.register_local_worker().await });
            match res {
                Ok(worker) => {
                    self.selected_worker_id = Some(worker.worker_id.clone());
                    if let Some(slot) = self
                        .snapshot
                        .workers
                        .iter_mut()
                        .find(|w| w.worker_id == worker.worker_id)
                    {
                        *slot = worker;
                    } else {
                        self.snapshot.workers.push(worker);
                    }
                    self.inspector_open = true;
                    self.inspector_tab = InspectorTab::Worker;
                    self.status_message = None;
                }
                Err(e) => {
                    self.status_message = Some(format!("Restart Inductor to add local worker: {e:#}"));
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn worker_direct_action(
        &mut self,
        worker_id: String,
        recheck: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        if let Ok(ind) = InductorClient::from_lock(&lock) {
            let res = self.rt.block_on(async move {
                let grant = ind
                    .mint_worker_token(&worker_id, bm_protocol::GrantScope::Admin, Some(120))
                    .await?;
                let worker = WorkerClient::from_grant(&grant)?;
                if recheck {
                    worker.recheck_capabilities().await
                } else {
                    worker.toggle_drain().await
                }
            });
            match res {
                Ok(updated) => {
                    if let Some(slot) = self
                        .snapshot
                        .workers
                        .iter_mut()
                        .find(|w| w.worker_id == updated.worker_id)
                    {
                        *slot = updated;
                    }
                    self.status_message = Some(if recheck {
                        "Capabilities re-checked.".to_owned()
                    } else {
                        "Worker drain state updated.".to_owned()
                    });
                }
                Err(e) => self.status_message = Some(format!("Worker action failed: {e:#}")),
            }
        }
        cx.notify();
    }

    pub(crate) fn load_character_segments(
        &mut self,
        character_id: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_character_id = Some(character_id.clone());
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let res = self
                .rt
                .block_on(async move { client.character_segments(&character_id, 0, 50).await });
            match res {
                Ok(page) => self.snapshot.segments = Some(page),
                Err(e) => self.status_message = Some(format!("Segment fetch failed: {e:#}")),
            }
        }
        cx.notify();
    }

    pub(crate) fn preview_cast_impact(
        &mut self,
        character_id: String,
        is_merge: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        let other = self
            .snapshot
            .characters
            .iter()
            .find(|c| c.id != character_id)
            .map(|c| c.id.clone());
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let cid = character_id.clone();
            let other_clone = other.clone();
            let res = self.rt.block_on(async move {
                if is_merge {
                    let target = other_clone
                        .ok_or_else(|| anyhow::anyhow!("no second character to merge into"))?;
                    client.merge_characters(&cid, &target, true).await
                } else {
                    client
                        .replace_character_voice(&cid, "preview", true, true)
                        .await
                }
            });
            match res {
                Ok(impact) => {
                    let (label, op) = if is_merge {
                        (
                            "Character Merge",
                            PendingCastOp::Merge {
                                from: character_id,
                                into: other.unwrap_or_default(),
                            },
                        )
                    } else {
                        (
                            "Voice Replace",
                            PendingCastOp::ReplaceVoice {
                                character_id,
                                voice: "preview".to_owned(),
                            },
                        )
                    };
                    self.pending_cast_op = Some(op);
                    self.snapshot.pending_impact = Some((label.to_owned(), impact));
                }
                Err(e) => self.status_message = Some(format!("Impact preview failed: {e:#}")),
            }
        }
        cx.notify();
    }

    pub(crate) fn confirm_cast_impact(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.pending_cast_op.take() else {
            return;
        };
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        if let Ok(client) = InductorClient::from_lock(&lock) {
            let res = self.rt.block_on(async move {
                match op {
                    PendingCastOp::ReplaceVoice {
                        character_id,
                        voice,
                    } => {
                        client
                            .replace_character_voice(&character_id, &voice, true, false)
                            .await
                    }
                    PendingCastOp::Merge { from, into } => {
                        client.merge_characters(&from, &into, false).await
                    }
                }
            });
            match res {
                Ok(impact) => {
                    self.snapshot.pending_impact = None;
                    self.status_message = Some(format!(
                        "Applied cast change ({} segment(s), {} chapter(s)).",
                        impact.affected_segments, impact.affected_chapters
                    ));
                    self.refresh_from_lock();
                }
                Err(e) => self.status_message = Some(format!("Cast mutation failed: {e:#}")),
            }
        }
        cx.notify();
    }

    pub(crate) fn fetch_live_packs(&mut self, cx: &mut Context<Self>) {
        let url = self.config.resolved_config().registry_url;
        let res = self
            .rt
            .block_on(async move { client::fetch_live_registry(&url).await });
        match res {
            Ok(list) => {
                self.snapshot.live_packs = list;
                self.pack_source = PackSource::LiveR2;
                self.status_message = Some(format!(
                    "Loaded {} pack(s) from live R2 registry.",
                    self.snapshot.live_packs.len()
                ));
            }
            Err(e) => {
                self.status_message = Some(format!("Live R2 fetch failed (offline?): {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_chain_action(
        &mut self,
        action: crate::ui::inspector::ChainAction,
        cx: &mut Context<Self>,
    ) {
        use crate::ui::inspector::ChainAction;
        use bm_protocol::{TaskState, WorkerPolicyPatch};

        let (worker_id, step) = match &action {
            ChainAction::MoveUp { worker_id, step }
            | ChainAction::MoveDown { worker_id, step }
            | ChainAction::Toggle { worker_id, step } => (worker_id.clone(), step.clone()),
        };
        let Some(worker) = self
            .snapshot
            .workers
            .iter()
            .find(|w| w.worker_id == worker_id)
            .cloned()
        else {
            return;
        };
        let mut order: Vec<String> = worker
            .priority_chain
            .entries
            .iter()
            .map(|e| e.step.clone())
            .collect();
        let mut disabled: Vec<String> = worker
            .priority_chain
            .entries
            .iter()
            .filter(|e| e.state == TaskState::Disabled)
            .map(|e| e.step.clone())
            .collect();

        match action {
            ChainAction::MoveUp { .. } => {
                if let Some(pos) = order.iter().position(|s| s == &step) {
                    if pos > 0 {
                        order.swap(pos, pos - 1);
                    }
                }
            }
            ChainAction::MoveDown { .. } => {
                if let Some(pos) = order.iter().position(|s| s == &step) {
                    if pos + 1 < order.len() {
                        order.swap(pos, pos + 1);
                    }
                }
            }
            ChainAction::Toggle { .. } => {
                if let Some(pos) = disabled.iter().position(|s| s == &step) {
                    disabled.remove(pos);
                } else {
                    disabled.push(step);
                }
            }
        }

        let patch = WorkerPolicyPatch {
            priority_chain: Some(order),
            disabled_steps: Some(disabled),
            ..Default::default()
        };
        let Some(ws) = self.active_workspace.clone() else {
            return;
        };
        let LockStatus::Running(lock) = launcher::inspect_lock(&ws.dir) else {
            return;
        };
        if let Ok(ind) = InductorClient::from_lock(&lock) {
            let res = self.rt.block_on(async move {
                client::update_worker_policy_with_fallback(&ind, &worker_id, &patch).await
            });
            match res {
                Ok(updated) => {
                    if let Some(slot) = self
                        .snapshot
                        .workers
                        .iter_mut()
                        .find(|w| w.worker_id == updated.worker_id)
                    {
                        *slot = updated;
                    }
                }
                Err(e) => {
                    self.status_message = Some(format!("Priority Chain update failed: {e:#}"));
                }
            }
        }
        cx.notify();
    }

    /// Clears `<store_dir>/cache` if present and reports status.
    pub(crate) fn clear_preview_cache(&mut self, cx: &mut Context<Self>) {
        let cache_dir = self.config.store_dir.join("cache");
        if cache_dir.exists() {
            match std::fs::remove_dir_all(&cache_dir) {
                Ok(()) => {
                    let _ = std::fs::create_dir_all(&cache_dir);
                    self.status_message = Some("Preview cache cleared.".to_owned());
                }
                Err(e) => {
                    self.status_message = Some(format!("Failed to clear cache: {e}"));
                }
            }
        } else {
            self.status_message = Some("Preview cache is already empty.".to_owned());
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
            self.status_message = Some(format!("Could not open editor: {e:#}"));
        }
        cx.notify();
    }
}
