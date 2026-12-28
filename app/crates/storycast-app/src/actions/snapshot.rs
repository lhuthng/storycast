//! Snapshot fetching and SSE subscription for local-lock and remote-tunnel Conductors.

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
            self.workspace_loading = false;
            self.loading_step = None;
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
                self.workspace_loading = false;
                self.loading_step = None;
                self.sse_rx = None;
                self.snapshot.stale_notice = Some(
                    "Found a stale .conductor.lock from an exited process. Right-click Conductor or open its details to start."
                        .to_owned(),
                );
            }
            LockStatus::Absent => {
                self.snapshot.conductor_online = false;
                self.snapshot.conductor_connecting = false;
                self.snapshot.preflight = None;
                self.workspace_loading = false;
                self.loading_step = None;
                self.snapshot.conductor_url = None;
                self.sse_rx = None;
                if self.snapshot.packs.is_empty() {
                    self.snapshot.packs = scan_local_store_packs(&self.config.store_dir);
                }
            }
        }
    }

    fn fetch_snapshot(&mut self, client: ConductorClient) {
        if self.snapshot_in_flight {
            return;
        }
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
            let configured_workers = client.configured_workers().await.unwrap_or_default();
            let settings = client
                .settings()
                .await
                .unwrap_or(serde_json::Value::Null);
            step("Reading chapters…");
            let chapters = match client.chapters().await {
                Ok(list) => list,
                Err(e) => {
                    let _ = tx.send(UiUpdate::ChaptersError {
                        epoch,
                        msg: format!("Failed to read chapters: {e:#}"),
                    });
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
            step("Checking resources…");
            let preflight = client.preflight().await.ok();
            let scripts = client.scripts().await.unwrap_or_default();
            step("Reading cast…");
            let characters = client.characters().await.unwrap_or_default();
            let voices = client.voices().await.unwrap_or_default();
            let target_cid = selected_char.or_else(|| characters.first().map(|c| c.id.clone()));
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
                settings,
                chapters,
                logs,
                packs,
                preflight,
                characters,
                voices,
                scripts,
                segments,
                url,
                sse_client,
            })));
        });
    }

    pub(super) fn apply_fetched_snapshot(&mut self, data: FetchedSnapshot) {
        self.snapshot_in_flight = false;
        if data.epoch != self.refresh_epoch {
            return;
        }
        self.workspace_loading = false;
        self.loading_step = None;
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
        // Preserve newer SSE worker updates when a snapshot started before them.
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
        // Hydrate in-flight worker and chapter stages so fresh connections immediately
        // reflect running work instead of waiting for the next SSE job event.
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
        self.snapshot.packs = if data.packs.is_empty() {
            scan_local_store_packs(&self.config.store_dir)
        } else {
            data.packs
        };
        self.snapshot.preflight = if self.snapshot.conductor_online {
            data.preflight
        } else {
            None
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
            self.selected_character_id = self.snapshot.characters.first().map(|c| c.id.clone());
        }
        if self.snapshot.conductor_online && self.sse_rx.is_none() {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let sse_client = data.sse_client;
            self.rt.spawn(async move {
                let _ = sse_client.subscribe_events(tx).await;
            });
            self.sse_rx = Some(rx);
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
