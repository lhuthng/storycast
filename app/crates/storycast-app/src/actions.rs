//! Control-plane actions, workspace switching, and async `UiUpdate` dispatcher for `StorycastApp`.

mod cast;
mod conductor;
mod events;
mod manual;
mod models;
mod playback;
mod preflight;
mod providers;
mod remote;
mod settings;
mod snapshot;
mod types;
mod updates;
mod workers;

pub(crate) use types::*;

use super::*;
use bm_protocol::WorkspaceDescriptor;
use state::ConnectingState;
use std::future::Future;

impl StorycastApp {
    /// Resolves the active Conductor client (remote or local lock) and spawns an async task.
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

    pub(crate) fn stash_active_local_workspace(&mut self) {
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
    }

    /// Resets every per-workspace transient/lazy/settings state when switching targets.
    pub(crate) fn reset_workspace_transient_state(&mut self) {
        self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
        self.snapshot_in_flight = false;
        self.connecting = None;
        self.local_browse_offline = false;
        self.sse_rx = None;
        self.snapshot = WorkspaceSnapshot::default();
        self.selected_entity = None;
        self.selected_character_id = None;
        self.cast_loaded = false;
        self.cast_loading = false;
        self.segments_loading = false;
        self.packs_loaded = false;
        self.packs_loading = false;
        self.scripts_loaded = false;
        self.scripts_loading = false;
        self.ws_form = ui::settings::WorkspaceSettingsForm::default();
        self.providers.clear();
        self.providers_loaded = false;
        self.providers_loading = false;
        self.provider_form = None;
        self.provider_models = None;
        self.provider_test = None;
        self.provider_delete_error = None;
        self.models_form = ui::settings::ModelsForm::default();
        self.model_picker = None;
        self.stats = None;
        self.stats_loaded = false;
        self.stats_loading = false;
        self.stats_last_refresh = None;
        self.settings_input = None;
        self.settings_search_due = None;
        self.overlay = None;
    }

    fn fetch_initial_segments_for(&mut self, character_id: String) {
        let epoch = self.refresh_epoch;
        self.segments_loading = true;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            if let Ok(page) = client.character_segments(&character_id, 0, 50).await {
                let _ = tx.send(UiUpdate::SegmentsLoaded { epoch, page });
            }
        });
        if !started {
            self.segments_loading = false;
        }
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

    /// Left-click on a local workspace: selects it without auto-starting its conductor.
    /// If a conductor is already running for that workspace, attaches immediately with feedback.
    pub(crate) fn select_local_workspace(&mut self, entry: RecentWorkspace) {
        if self
            .active_workspace
            .as_ref()
            .is_some_and(|cur| cur.descriptor_path == entry.descriptor_path)
            && self.active_remote.is_none()
        {
            return;
        }
        self.clear_active_remote();
        self.stash_active_local_workspace();
        self.reset_workspace_transient_state();

        let lock_running = matches!(launcher::inspect_lock(&entry.dir), LockStatus::Running(_));
        if let Some(cached) = self.workspace_cache.remove(&entry.descriptor_path) {
            self.snapshot = cached.snapshot;
            self.selected_entity = cached.selected_entity;
            self.selected_character_id = cached.selected_character_id;
            self.ws_form.sync(&self.snapshot.settings);
        }
        self.active_workspace = Some(entry.clone());
        self.clear_bm_missing();

        if lock_running {
            if !self.snapshot.conductor_online {
                self.connecting = Some(ConnectingState {
                    label: entry.title,
                    step: "Connecting to local conductor…".to_owned(),
                    is_remote: false,
                    target_key: entry.descriptor_path.display().to_string(),
                });
            }
            self.refresh_from_lock();
        } else {
            self.snapshot.conductor_online = false;
            self.snapshot.conductor_connecting = false;
        }
    }

    pub(crate) fn start_local_workspace(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(ws) = self
            .config
            .recent_workspaces
            .iter()
            .find(|w| w.descriptor_path == path)
            .cloned()
        {
            self.select_local_workspace(ws.clone());
            self.connecting = Some(ConnectingState {
                label: ws.title,
                step: "Starting local conductor…".to_owned(),
                is_remote: false,
                target_key: ws.descriptor_path.display().to_string(),
            });
            self.start_or_refresh_local(cx);
        }
    }

    pub(crate) fn remove_recent_workspace(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.config.remove_workspace(&path);
        let _ = self.config.save_default();
        self.workspace_cache.remove(&path);
        if self
            .active_workspace
            .as_ref()
            .is_some_and(|w| w.descriptor_path == path)
        {
            self.active_workspace = None;
            self.reset_workspace_transient_state();
        }
        cx.notify();
    }

    pub(crate) fn cancel_connect(&mut self, cx: &mut Context<Self>) {
        self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
        self.connecting = None;
        self.snapshot.conductor_connecting = false;
        self.snapshot_in_flight = false;
        self.set_status(StatusTone::Info, "Connection cancelled.");
        cx.notify();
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
                self.select_local_workspace(entry);
                self.view = CenterView::Fleet;
            }
            Err(e) => {
                self.set_status(StatusTone::Error, format!("Failed to open .storycast: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn select_pack_action(
        &mut self,
        kind: bm_protocol::PackKind,
        id: String,
        version: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_pack = Some((kind, id.clone()));
        let src_tag = match self.pack_source {
            PackSource::Local => "local",
            PackSource::LiveR2 => "live",
        };
        let cache_key = format!("{src_tag}:{}:{id}", kind.as_str());
        if self.pack_details.contains_key(&cache_key) {
            self.pack_detail_loading = None;
            cx.notify();
            return;
        }
        self.pack_detail_loading = Some(cache_key.clone());
        let tx = self.ui_tx.clone();
        match self.pack_source {
            PackSource::LiveR2 => {
                let url = self.config.resolved_config().registry_url;
                self.rt.spawn(async move {
                    match client::fetch_live_pack_detail(&url, kind, &id).await {
                        Ok(detail) => {
                            let _ = tx.send(UiUpdate::PackDetailLoaded {
                                key: cache_key,
                                detail,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(UiUpdate::Status(
                                StatusTone::Error,
                                format!("Pack manifest fetch failed: {e:#}"),
                            ));
                        }
                    }
                });
            }
            PackSource::Local => {
                let store_dir = self.config.store_dir.clone();
                std::thread::spawn(move || {
                    let detail =
                        client::scan_local_pack_detail(&store_dir, kind, &id, &version);
                    let _ = tx.send(UiUpdate::PackDetailLoaded {
                        key: cache_key,
                        detail,
                    });
                });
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
        let tx = self.ui_tx.clone();
        let store_dir = self.config.store_dir.clone();
        self.rt.spawn(async move {
            let res: std::io::Result<bool> = tokio::task::spawn_blocking(move || {
                if cache_dir.exists() {
                    std::fs::remove_dir_all(&cache_dir)?;
                    let _ = std::fs::create_dir_all(&cache_dir);
                    Ok(true)
                } else {
                    Ok(false)
                }
            })
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())));
            match res {
                Ok(true) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Ok,
                        "Preview cache cleared.".to_owned(),
                    ));
                }
                Ok(false) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Info,
                        "Preview cache is already empty.".to_owned(),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Failed to clear cache: {e}"),
                    ));
                }
            }
            let (bm_path, preview_bytes) = tokio::task::spawn_blocking(move || {
                (
                    launcher::find_bm_binary(&store_dir),
                    launcher::dir_size_bytes(&store_dir.join("cache")),
                )
            })
            .await
            .unwrap_or((None, 0));
            let _ = tx.send(UiUpdate::LocalStoreStats {
                bm_path,
                preview_bytes,
            });
        });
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

    pub(crate) fn open_file_in_editor(&mut self, path: &str, cx: &mut Context<Self>) {
        let local_target = PathBuf::from(path);
        if !local_target.exists() {
            if let Some(remote) = self.active_remote.as_ref() {
                if let Some(ssh_host) = remote
                    .ssh_host
                    .as_deref()
                    .map(str::trim)
                    .filter(|h| !h.is_empty())
                    .map(str::to_owned)
                {
                    let editor = self.config.editor.clone();
                    let ssh_key = remote.ssh_key.clone();
                    let remote_path = path.to_owned();
                    let cache_dir = self.config.store_dir.join("cache");
                    let uses_scp = matches!(editor, ExternalEditor::Custom(_))
                        || ssh_key.as_deref().is_some_and(|k| !k.trim().is_empty());
                    if uses_scp {
                        let tx = self.ui_tx.clone();
                        std::thread::spawn(move || {
                            if let Err(e) = launcher::open_remote_in_editor(
                                &editor,
                                &ssh_host,
                                ssh_key.as_deref(),
                                &remote_path,
                                &cache_dir,
                            ) {
                                let _ = tx.send(UiUpdate::Status(
                                    StatusTone::Error,
                                    format!("Could not open remote file: {e:#}"),
                                ));
                            }
                        });
                        cx.notify();
                        return;
                    }
                    if let Err(e) = launcher::open_remote_in_editor(
                        &editor,
                        &ssh_host,
                        ssh_key.as_deref(),
                        &remote_path,
                        &cache_dir,
                    ) {
                        self.set_status(StatusTone::Error, format!("Could not open editor: {e:#}"));
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if let Err(e) = launcher::open_in_editor(&self.config.editor, &local_target) {
            self.set_status(StatusTone::Error, format!("Could not open editor: {e:#}"));
        }
        cx.notify();
    }
}
