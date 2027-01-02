//! Parallel snapshot fetching, SSE subscription, and lazy on-demand tab loaders.

use super::*;

impl StorycastApp {
    pub(crate) fn refresh_from_lock(&mut self) {
        if let Some(client) = self.remote_client.clone() {
            self.snapshot.conductor_connecting = !self.snapshot.conductor_online;
            self.fetch_snapshot(client);
            return;
        }
        let Some(ws) = self.active_workspace.clone() else {
            self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
            self.snapshot_in_flight = false;
            self.connecting = None;
            self.snapshot = WorkspaceSnapshot::default();
            self.sse_rx = None;
            return;
        };
        match launcher::inspect_lock(&ws.dir) {
            LockStatus::Running(lock) => {
                self.snapshot.conductor_connecting = !self.snapshot.conductor_online;
                if let Ok(client) = ConductorClient::from_lock(&lock) {
                    self.fetch_snapshot(client);
                }
            }
            LockStatus::Stale(_) => {
                self.snapshot.conductor_online = false;
                self.snapshot.conductor_connecting = false;
                self.snapshot.preflight = None;
                self.connecting = None;
                self.sse_rx = None;
                self.snapshot.stale_notice = Some(
                    "Found a stale .conductor.lock from an exited process. Click Start Conductor to recover."
                        .to_owned(),
                );
            }
            LockStatus::Absent => {
                self.snapshot.conductor_online = false;
                self.snapshot.conductor_connecting = false;
                self.snapshot.preflight = None;
                self.connecting = None;
                self.snapshot.conductor_url = None;
                self.sse_rx = None;
            }
        }
    }

    /// Fetches only core workspace state in parallel (`tokio::join!`); Cast, Packs, Scripts,
    /// Compositions, and Stage Graphs load lazily on demand with invalidation caches.
    fn fetch_snapshot(&mut self, client: ConductorClient) {
        if self.snapshot_in_flight {
            self.snapshot_refresh_pending = true;
            return;
        }
        let tx = self.ui_tx.clone();
        let sse_client = client.clone();
        let epoch = self.refresh_epoch;
        let workers_seq = self.workers_sse_seq;
        self.snapshot_in_flight = true;
        let step_tx = tx.clone();
        let step = move |msg: &str| {
            let _ = step_tx.send(UiUpdate::LoadingStep(epoch, msg.to_owned()));
        };
        self.rt.spawn(async move {
            step("Syncing conductor state…");
            let log_filter = bm_protocol::LogFilter {
                limit: Some(150),
                ..Default::default()
            };
            let (
                health_res,
                join_res,
                workers_res,
                cfg_workers_res,
                settings_res,
                chapters_res,
                logs_res,
                preflight_res,
            ) = futures_util::join!(
                client.health(),
                client.join_info(),
                client.workers(),
                client.configured_workers(),
                client.settings(),
                client.chapters(),
                client.logs(&log_filter),
                client.preflight(),
            );
            let chapters = match chapters_res {
                Ok(list) => list,
                Err(e) => {
                    let _ = tx.send(UiUpdate::ChaptersError {
                        epoch,
                        msg: format!("Failed to read chapters: {e:#}"),
                    });
                    Vec::new()
                }
            };
            let url = client.base_url().to_owned();
            let _ = tx.send(UiUpdate::SnapshotLoaded(Box::new(FetchedSnapshot {
                epoch,
                workers_seq,
                health: health_res.ok(),
                join_info: join_res.ok(),
                workers: workers_res.unwrap_or_default(),
                configured_workers: cfg_workers_res.unwrap_or_default(),
                settings: settings_res.unwrap_or(serde_json::Value::Null),
                chapters,
                logs: logs_res.unwrap_or_default(),
                preflight: preflight_res.ok(),
                url,
                sse_client,
            })));
        });
    }

    /// Lazily loads Cast characters + voices when entering Cast Studio or opening Voice Studio.
    pub(crate) fn ensure_cast_loaded(&mut self) {
        if self.cast_loaded || self.cast_loading || !self.snapshot.conductor_online {
            return;
        }
        let epoch = self.refresh_epoch;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let (chars_res, voices_res) = futures_util::join!(client.characters(), client.voices());
            let characters = chars_res.unwrap_or_default();
            let voices = voices_res.unwrap_or_default();
            let _ = tx.send(UiUpdate::CastIndexLoaded {
                epoch,
                characters,
                voices,
            });
        });
        if started {
            self.cast_loading = true;
        }
    }

    /// Lazily loads voice catalog (used when opening Voice Studio from Chapters without visiting Cast).
    pub(crate) fn ensure_voices_loaded(&mut self) {
        if !self.snapshot.voices.is_empty() || !self.snapshot.conductor_online {
            return;
        }
        let epoch = self.refresh_epoch;
        self.spawn_conductor_task(move |client, tx| async move {
            if let Ok(voices) = client.voices().await {
                let _ = tx.send(UiUpdate::VoicesLoaded { epoch, voices });
            }
        });
    }

    /// Lazily loads installed packs off the UI thread (conductor registry or local store scan).
    pub(crate) fn ensure_packs_loaded(&mut self) {
        if self.packs_loaded || self.packs_loading {
            return;
        }
        let epoch = self.refresh_epoch;
        let store_dir = self.config.store_dir.clone();
        if self.snapshot.conductor_online {
            let started = self.spawn_conductor_task(move |client, tx| async move {
                let packs = match client.registry_packs().await {
                    Ok(list) if !list.is_empty() => list,
                    _ => tokio::task::spawn_blocking(move || scan_local_store_packs(&store_dir))
                        .await
                        .unwrap_or_default(),
                };
                let _ = tx.send(UiUpdate::PacksLoaded { epoch, packs });
            });
            if started {
                self.packs_loading = true;
            }
        } else {
            self.packs_loading = true;
            let tx = self.ui_tx.clone();
            self.rt.spawn(async move {
                let packs = tokio::task::spawn_blocking(move || scan_local_store_packs(&store_dir))
                    .await
                    .unwrap_or_default();
                let _ = tx.send(UiUpdate::PacksLoaded { epoch, packs });
            });
        }
    }

    /// Lazily loads workspace scripts when entering the Scripts tab.
    pub(crate) fn ensure_scripts_loaded(&mut self) {
        if self.scripts_loaded || self.scripts_loading || !self.snapshot.conductor_online {
            return;
        }
        let epoch = self.refresh_epoch;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let scripts = client.scripts().await.unwrap_or_default();
            let _ = tx.send(UiUpdate::ScriptsLoaded { epoch, scripts });
        });
        if started {
            self.scripts_loading = true;
        }
    }

    /// Computes local `bm` path and preview cache size off the UI thread (never inside `render()`).
    pub(crate) fn refresh_local_store_stats(&mut self) {
        let store_dir = self.config.store_dir.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let (bm_path, preview_bytes) = tokio::task::spawn_blocking(move || {
                let bm = launcher::find_bm_binary(&store_dir);
                let bytes = launcher::dir_size_bytes(&store_dir.join("cache"));
                (bm, bytes)
            })
            .await
            .unwrap_or((None, 0));
            let _ = tx.send(UiUpdate::LocalStoreStats {
                bm_path,
                preview_bytes,
            });
        });
    }

    pub(super) fn apply_fetched_snapshot(&mut self, data: FetchedSnapshot) {
        self.snapshot_in_flight = false;
        if data.epoch != self.refresh_epoch {
            return;
        }
        self.connecting = None;
        self.snapshot.conductor_online = data.health.is_some();
        self.snapshot.conductor_connecting = false;
        self.snapshot.run_state = data
            .health
            .as_ref()
            .map(|h| h.state.clone())
            .unwrap_or_else(|| "offline".to_owned());
        self.snapshot.conductor_version = data.health.map(|h| h.version);
        self.snapshot.conductor_url = Some(data.url);
        self.snapshot.join_info = data.join_info;
        if data.workers_seq == self.workers_sse_seq {
            self.snapshot.workers = data.workers;
        }
        self.snapshot.configured_workers = data.configured_workers;
        self.snapshot.settings = data.settings;
        if self.ws_form.field.is_none() && !self.ws_form.dirty {
            self.ws_form.sync(&self.snapshot.settings);
        }
        self.sync_models_form(true);
        self.snapshot.chapters = data.chapters;
        self.snapshot.bump_chapters_version();

        if self.snapshot.is_running() {
            if data.workers_seq == self.workers_sse_seq {
                self.snapshot.worker_active_stage.clear();
                self.snapshot.worker_active_counts.clear();
                for w in &self.snapshot.workers {
                    if w.online && w.active_jobs > 0 {
                        let st = w
                            .active_step
                            .as_deref()
                            .and_then(state::TaskStage::from_step)
                            .unwrap_or(state::TaskStage::Speak);
                        self.snapshot.worker_active_stage.insert(w.alias.clone(), st);
                        self.snapshot
                            .worker_active_counts
                            .insert(w.alias.clone(), w.active_jobs);
                    }
                }
            }
            self.snapshot.chapter_active_stage.clear();
            self.snapshot.chapter_active_counts.clear();
            for ch in &self.snapshot.chapters {
                if ch.active_jobs > 0 {
                    let st = ch
                        .active_step
                        .as_deref()
                        .and_then(state::TaskStage::from_step)
                        .unwrap_or(state::TaskStage::Speak);
                    self.snapshot.chapter_active_stage.insert(ch.ordinal, st);
                    self.snapshot
                        .chapter_active_counts
                        .insert(ch.ordinal, ch.active_jobs);
                }
            }
        } else {
            self.snapshot.worker_active_stage.clear();
            self.snapshot.worker_active_counts.clear();
            self.snapshot.chapter_active_stage.clear();
            self.snapshot.chapter_active_counts.clear();
        }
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
        let failed_ordinals: std::collections::BTreeSet<usize> = self
            .snapshot
            .chapters
            .iter()
            .filter(|ch| self.snapshot.chapter_is_failed(ch))
            .map(|ch| ch.ordinal)
            .collect();
        self.snapshot
            .retrying_chapters
            .retain(|ord| failed_ordinals.contains(ord));
        self.snapshot
            .chapter_retry_errors
            .retain(|ord, _| failed_ordinals.contains(ord));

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
        self.snapshot.preflight = if self.snapshot.conductor_online {
            data.preflight
        } else {
            None
        };
        if self.selected_entity.is_none() {
            self.selected_entity = self
                .snapshot
                .workers
                .first()
                .map(|w| entity::EntityRef::Worker(w.worker_id.clone()));
        }
        if self.snapshot.conductor_online && self.sse_rx.is_none() {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let sse_client = data.sse_client;
            self.rt.spawn(async move {
                let _ = sse_client.subscribe_events(tx).await;
            });
            self.sse_rx = Some(rx);
        }
        // Trigger lazy reload only for the currently visible tab.
        match self.view {
            CenterView::Cast => self.ensure_cast_loaded(),
            CenterView::Packs => self.ensure_packs_loaded(),
            CenterView::Scripts => self.ensure_scripts_loaded(),
            _ => {}
        }
        if std::mem::take(&mut self.snapshot_refresh_pending) {
            self.refresh_from_lock();
        }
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
                summary: None,
                covers: Vec::new(),
                args: Vec::new(),
                limits: None,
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
