//! Connect Remote Conductor: modal submit, SSH tunnel setup, and activation.

use super::*;

use anyhow::Context as _;
use app_config::RemoteConductor;
use remote_tunnel::{
    check_remote_conductor, discover_remote_workspaces, ensure_remote_conductor,
    StartRemoteOutcome,
};
use ui::connect_remote::{ConnectMode, RemoteField};

impl StorycastApp {
    pub(crate) fn open_connect_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote_form.ssh_host.trim().is_empty() {
            if let Some(last) = self
                .config
                .remote_conductors
                .iter()
                .rev()
                .find(|r| r.ssh_host.as_deref().is_some_and(|h| !h.trim().is_empty()))
            {
                self.remote_form.ssh_host = last.ssh_host.clone().unwrap_or_default();
                if self.remote_form.ssh_key.trim().is_empty() {
                    self.remote_form.ssh_key = last.ssh_key.clone().unwrap_or_default();
                }
            }
        }
        self.remote_form.open();
        self.overlay = Some(Overlay::ConnectRemote);
        self.needs_modal_focus = true;
        cx.notify();
    }

    pub(crate) fn close_connect_remote(&mut self, cx: &mut Context<Self>) {
        self.remote_form.error = None;
        self.remote_form.connecting = false;
        self.remote_form.searching = false;
        if matches!(self.overlay, Some(Overlay::ConnectRemote)) {
            self.overlay = None;
        }
        cx.notify();
    }

    pub(crate) fn set_remote_mode(&mut self, mode: ConnectMode, cx: &mut Context<Self>) {
        self.remote_form.set_mode(mode);
        cx.notify();
    }

    pub(crate) fn set_remote_field(&mut self, field: RemoteField, cx: &mut Context<Self>) {
        self.remote_form.field = field;
        self.remote_form.selected_all = false;
        cx.notify();
    }

    pub(crate) fn pick_remote_ssh_key(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = launcher::pick_ssh_key_file() {
            self.remote_form.ssh_key = path;
            self.remote_form.error = None;
            self.remote_form.discovered.clear();
            self.remote_form.selected_workspace = None;
        }
        cx.notify();
    }

    pub(crate) fn find_remote_workspaces(&mut self, cx: &mut Context<Self>) {
        if self.remote_form.searching {
            return;
        }
        let host = self.remote_form.ssh_host.trim().to_owned();
        if host.is_empty() {
            self.remote_form.error = Some("SSH host is required.".to_owned());
            cx.notify();
            return;
        }
        let key = self.remote_form.ssh_key.trim().to_owned();
        let base = self.remote_form.remote_workspace.trim().to_owned();
        self.remote_form.error = None;
        self.remote_form.searching = true;
        self.remote_form.discovered.clear();
        self.remote_form.selected_workspace = None;
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let host_task = host.clone();
            let res = tokio::task::spawn_blocking(move || {
                discover_remote_workspaces(
                    &host_task,
                    if key.is_empty() { None } else { Some(key.as_str()) },
                    if base.is_empty() {
                        None
                    } else {
                        Some(base.as_str())
                    },
                )
            })
            .await;
            let update = match res {
                Ok(Ok(entries)) => UiUpdate::RemoteWorkspacesFound { host, entries },
                Ok(Err(e)) => UiUpdate::RemoteWorkspacesFailed {
                    host,
                    msg: format!("{e:#}"),
                },
                Err(e) => UiUpdate::RemoteWorkspacesFailed {
                    host,
                    msg: format!("discovery task failed: {e}"),
                },
            };
            let _ = tx.send(update);
        });
        cx.notify();
    }

    pub(crate) fn select_remote_workspace(&mut self, dir: String, cx: &mut Context<Self>) {
        self.remote_form.selected_workspace = Some(dir.clone());
        self.remote_form.remote_workspace = dir;
        self.remote_form.error = None;
        cx.notify();
    }

    pub(crate) fn submit_connect_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote_form.connecting {
            return;
        }
        let entry = match self.remote_form.to_entry() {
            Ok(entry) => entry,
            Err(msg) => {
                self.remote_form.error = Some(msg);
                cx.notify();
                return;
            }
        };
        self.remote_form.error = None;
        self.remote_form.connecting = true;
        self.spawn_remote_connect(entry, true, false);
        cx.notify();
    }

    pub(crate) fn handle_connect_remote_key(
        &mut self,
        ev: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            self.close_connect_remote(cx);
            return;
        }
        if key == "enter" {
            self.submit_connect_remote(cx);
            return;
        }
        if key == "tab" {
            self.remote_form.next_field();
            cx.notify();
            return;
        }
        let editing_workspace = self.remote_form.field == RemoteField::RemoteWorkspace;
        let accel = ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control;
        if accel && key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                let clean = text.replace(['\r', '\n'], "");
                if self.remote_form.selected_all {
                    if let Some(buf) = self.remote_form.active_mut() {
                        buf.clear();
                    }
                    self.remote_form.selected_all = false;
                }
                if let Some(buf) = self.remote_form.active_mut() {
                    buf.push_str(&clean);
                }
                if editing_workspace {
                    self.remote_form.selected_workspace = None;
                }
                self.remote_form.error = None;
            }
            cx.notify();
            return;
        }
        if accel {
            return;
        }
        match key {
            "backspace" | "delete" => {
                if self.remote_form.selected_all {
                    if let Some(buf) = self.remote_form.active_mut() {
                        buf.clear();
                    }
                    self.remote_form.selected_all = false;
                } else if let Some(buf) = self.remote_form.active_mut() {
                    buf.pop();
                }
                if editing_workspace {
                    self.remote_form.selected_workspace = None;
                }
            }
            _ => {
                if let Some(ch) = &ev.keystroke.key_char {
                    if self.remote_form.selected_all {
                        if let Some(buf) = self.remote_form.active_mut() {
                            buf.clear();
                        }
                        self.remote_form.selected_all = false;
                    }
                    if let Some(buf) = self.remote_form.active_mut() {
                        buf.push_str(ch);
                    }
                    if editing_workspace {
                        self.remote_form.selected_workspace = None;
                    }
                }
            }
        }
        self.remote_form.error = None;
        cx.notify();
    }

    pub(crate) fn activate_remote(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(entry) = self
            .config
            .remote_conductors
            .iter()
            .find(|r| r.name == name)
            .cloned()
        else {
            return;
        };
        if self
            .active_remote
            .as_ref()
            .is_some_and(|r| r.name == entry.name)
            && self.snapshot.conductor_online
            && (self.remote_tunnel.is_some() || entry.ssh_host.is_none())
        {
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        self.set_status(
            StatusTone::Working,
            format!("Connecting to remote {}…", entry.name),
        );
        self.spawn_remote_connect(entry, false, false);
        cx.notify();
    }

    pub(crate) fn disconnect_remote(&mut self, name: String, cx: &mut Context<Self>) {
        if self
            .active_remote
            .as_ref()
            .is_some_and(|r| r.name == name)
        {
            self.clear_active_remote();
            self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
            self.snapshot_in_flight = false;
            self.snapshot = WorkspaceSnapshot::default();
            self.sse_rx = None;
            self.workspace_loading = false;
            self.loading_step = None;
            self.selected_entity = None;
            self.selected_character_id = None;
            self.set_status(StatusTone::Info, format!("Disconnected from {name}."));
        }
        cx.notify();
    }

    pub(crate) fn remove_remote(&mut self, name: String, cx: &mut Context<Self>) {
        self.config.remove_remote(&name);
        let _ = self.config.save_default();
        self.disconnect_remote(name, cx);
    }

    /// Drops any active remote client and SSH tunnel; the ssh child dies on Drop.
    pub(crate) fn clear_active_remote(&mut self) {
        if self.active_remote.is_some() {
            self.stop_device_worker();
            self.stop_ssh_workers();
        }
        self.remote_tunnel = None;
        self.remote_client = None;
        self.active_remote = None;
        self.clear_bm_missing();
    }

    pub(super) fn attach_remote(
        &mut self,
        entry: RemoteConductor,
        client: ConductorClient,
        tunnel: Option<SshTunnel>,
    ) {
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
        self.snapshot = WorkspaceSnapshot::default();
        self.selected_entity = None;
        self.selected_character_id = None;
        self.ws_form = ui::settings::WorkspaceSettingsForm::default();
        self.workspace_loading = true;
        self.loading_step = Some("Connecting to remote Conductor…".to_owned());
        self.active_remote = Some(entry.clone());
        self.remote_client = Some(client);
        self.remote_tunnel = tunnel;
        self.config.upsert_remote(entry.clone());
        let _ = self.config.save_default();
        self.overlay = None;
        self.remote_form.clear();
        self.view = CenterView::Fleet;
        self.set_status(
            StatusTone::Ok,
            format!("Connected to remote conductor {}.", entry.name),
        );
        self.refresh_from_lock();
    }

    pub(super) fn attach_remote_offline(&mut self, entry: RemoteConductor) {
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
        self.snapshot = WorkspaceSnapshot::default();
        self.selected_entity = None;
        self.selected_character_id = None;
        self.ws_form = ui::settings::WorkspaceSettingsForm::default();
        self.workspace_loading = false;
        self.loading_step = None;
        self.active_remote = Some(entry.clone());
        self.remote_client = None;
        self.remote_tunnel = None;
        self.config.upsert_remote(entry);
        let _ = self.config.save_default();
        self.overlay = None;
        self.remote_form.clear();
        self.view = CenterView::Fleet;
        self.set_status(
            StatusTone::Info,
            "Remote conductor is offline — click Start to launch.",
        );
    }

    pub(crate) fn start_remote_conductor(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.active_remote.clone() else {
            self.set_status(StatusTone::Error, "No remote workspace open.");
            cx.notify();
            return;
        };
        if entry
            .remote_workspace
            .as_ref()
            .is_none_or(|w| w.trim().is_empty())
        {
            self.set_status(StatusTone::Error, "No remote workspace configured.");
            cx.notify();
            return;
        }
        if self.snapshot.conductor_connecting {
            return;
        }
        self.snapshot.conductor_connecting = true;
        self.set_status(StatusTone::Working, "Starting remote conductor…");
        self.spawn_remote_connect(entry, false, true);
        cx.notify();
    }

    fn spawn_remote_connect(&self, entry: RemoteConductor, from_modal: bool, force_start: bool) {
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = connect_remote_inner(&entry, force_start).await;
            let update = match result {
                Ok(RemoteConnectOutcome::Online(entry, client, tunnel)) => {
                    UiUpdate::RemoteConnected {
                        from_modal,
                        entry,
                        client,
                        tunnel,
                    }
                }
                Ok(RemoteConnectOutcome::Offline(entry)) => UiUpdate::RemoteOffline {
                    from_modal,
                    entry,
                },
                Ok(RemoteConnectOutcome::BmMissing(entry)) => UiUpdate::RemoteBmMissing {
                    from_modal,
                    entry,
                },
                Err(e) => UiUpdate::RemoteConnectFailed {
                    from_modal,
                    msg: format!("{e:#}"),
                },
            };
            let _ = tx.send(update);
        });
    }
}

enum RemoteConnectOutcome {
    Online(RemoteConductor, ConductorClient, Option<SshTunnel>),
    Offline(RemoteConductor),
    BmMissing(RemoteConductor),
}

async fn connect_remote_inner(
    entry: &RemoteConductor,
    force_start: bool,
) -> anyhow::Result<RemoteConnectOutcome> {
    let mut resolved = entry.clone();
    let (base_url, tunnel) =
        if let Some(host) = entry.ssh_host.clone().filter(|h| !h.trim().is_empty()) {
            let key = entry.ssh_key.clone().filter(|k| !k.trim().is_empty());
            let remote_port = if let Some(ws) = entry
                .remote_workspace
                .clone()
                .filter(|w| !w.trim().is_empty())
            {
                let (port, token) = if force_start {
                    let host_task = host.clone();
                    let key_task = key.clone();
                    let ws_task = ws.clone();
                    let outcome = tokio::task::spawn_blocking(move || {
                        ensure_remote_conductor(&host_task, key_task.as_deref(), &ws_task)
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("remote conductor task failed: {e}"))??;
                    match outcome {
                        StartRemoteOutcome::Started { port, token } => (port, token),
                        StartRemoteOutcome::BmMissing => {
                            return Ok(RemoteConnectOutcome::BmMissing(resolved));
                        }
                    }
                } else {
                    let host_task = host.clone();
                    let key_task = key.clone();
                    let ws_task = ws.clone();
                    let checked = tokio::task::spawn_blocking(move || {
                        check_remote_conductor(&host_task, key_task.as_deref(), &ws_task)
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("remote conductor check task failed: {e}"))??;
                    let Some(found) = checked else {
                        return Ok(RemoteConnectOutcome::Offline(resolved));
                    };
                    found
                };
                resolved.token = token;
                resolved.remote_port = Some(port);
                resolved.url = format!("http://127.0.0.1:{port}");
                port
            } else {
                let port = entry.remote_port.unwrap_or(9876);
                resolved.remote_port = Some(port);
                port
            };
            let tunnel = tokio::task::spawn_blocking(move || {
                SshTunnel::open(&host, key.as_deref(), remote_port)
            })
            .await
            .map_err(|e| anyhow::anyhow!("ssh tunnel task failed: {e}"))??;
            let url = format!("http://127.0.0.1:{}", tunnel.local_port());
            (url, Some(tunnel))
        } else {
            (entry.url.clone(), None)
        };
    let client = ConductorClient::new(base_url, resolved.token.clone())
        .with_context(|| format!("building client for {}", resolved.name))?;
    client
        .health()
        .await
        .with_context(|| format!("health check failed for {}", resolved.name))?;
    client
        .workspace()
        .await
        .with_context(|| format!("auth/workspace check failed for {}", resolved.name))?;
    Ok(RemoteConnectOutcome::Online(resolved, client, tunnel))
}
