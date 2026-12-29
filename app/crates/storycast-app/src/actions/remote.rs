//! Connect Remote Conductor: selection gate, immediate loading feedback, SSH tunnel, and lifecycle.

use super::*;

use anyhow::Context as _;
use app_config::RemoteConductor;
use remote_tunnel::{
    check_remote_conductor, discover_remote_workspaces, ensure_remote_conductor,
    StartRemoteOutcome,
};
use state::ConnectingState;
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

    pub(crate) fn select_remote_workspace_in_modal(&mut self, dir: String, cx: &mut Context<Self>) {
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
        let epoch = self.refresh_epoch;
        self.spawn_remote_connect(entry, epoch, true, false);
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

    /// Left-click on a remote sidebar item: selects it without auto-starting or silently hanging.
    pub(crate) fn select_remote_workspace(&mut self, name: String, cx: &mut Context<Self>) {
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
            && self.remote_client.is_some()
        {
            self.view = CenterView::Fleet;
            cx.notify();
            return;
        }
        self.clear_active_remote();
        self.stash_active_local_workspace();
        self.reset_workspace_transient_state();
        self.remote_known_offline = false;
        self.active_remote = Some(entry);
        self.view = CenterView::Fleet;
        cx.notify();
    }

    /// Explicit Connect action (from main gate card or sidebar right-click menu) with immediate feedback.
    pub(crate) fn connect_remote_now(&mut self, name: String, cx: &mut Context<Self>) {
        self.begin_remote_connect(name, false, cx);
    }

    /// Explicit Start Remote action (from main gate card or sidebar right-click menu).
    pub(crate) fn start_remote_now(&mut self, name: String, cx: &mut Context<Self>) {
        self.begin_remote_connect(name, true, cx);
    }

    fn begin_remote_connect(&mut self, name: String, force_start: bool, cx: &mut Context<Self>) {
        let Some(entry) = self
            .config
            .remote_conductors
            .iter()
            .find(|r| r.name == name)
            .cloned()
        else {
            return;
        };
        // Guard against duplicate parallel SSH connect attempts on double-click.
        if self
            .connecting
            .as_ref()
            .is_some_and(|c| c.is_remote && c.target_key == entry.name)
        {
            return;
        }
        if self
            .active_remote
            .as_ref()
            .is_some_and(|r| r.name == entry.name)
            && self.snapshot.conductor_online
            && self.remote_client.is_some()
        {
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        self.clear_active_remote();
        self.stash_active_local_workspace();
        self.reset_workspace_transient_state();
        self.active_remote = Some(entry.clone());
        self.remote_known_offline = false;
        self.view = CenterView::Fleet;
        let step_msg = if force_start {
            "Starting remote conductor via SSH…".to_owned()
        } else if entry.ssh_host.is_some() {
            "Opening SSH connection…".to_owned()
        } else {
            "Connecting to remote conductor…".to_owned()
        };
        self.connecting = Some(ConnectingState {
            label: format!("Remote · {}", entry.name),
            step: step_msg,
            is_remote: true,
            target_key: entry.name.clone(),
        });
        self.snapshot.conductor_connecting = true;
        let epoch = self.refresh_epoch;
        self.spawn_remote_connect(entry, epoch, false, force_start);
        cx.notify();
    }

    pub(crate) fn disconnect_remote(&mut self, name: String, cx: &mut Context<Self>) {
        if self
            .active_remote
            .as_ref()
            .is_some_and(|r| r.name == name)
        {
            self.clear_active_remote();
            self.reset_workspace_transient_state();
            self.set_status(StatusTone::Info, format!("Disconnected from {name}."));
        }
        cx.notify();
    }

    pub(crate) fn remove_remote(&mut self, name: String, cx: &mut Context<Self>) {
        self.config.remove_remote(&name);
        let _ = self.config.save_default();
        self.disconnect_remote(name, cx);
    }

    /// Drops active remote client and SSH tunnel; moves remote SSH worker cleanup off UI thread.
    pub(crate) fn clear_active_remote(&mut self) {
        if self.active_remote.is_some() {
            self.stop_device_worker();
            self.stop_ssh_workers_async();
        }
        self.remote_tunnel = None;
        self.remote_client = None;
        self.active_remote = None;
        self.remote_known_offline = false;
        self.clear_bm_missing();
    }

    pub(super) fn attach_remote(
        &mut self,
        entry: RemoteConductor,
        client: ConductorClient,
        tunnel: Option<SshTunnel>,
    ) {
        self.clear_active_remote();
        self.stash_active_local_workspace();
        self.reset_workspace_transient_state();
        self.connecting = Some(ConnectingState {
            label: format!("Remote · {}", entry.name),
            step: "Loading workspace snapshot…".to_owned(),
            is_remote: true,
            target_key: entry.name.clone(),
        });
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
        self.stash_active_local_workspace();
        self.reset_workspace_transient_state();
        self.active_remote = Some(entry.clone());
        self.remote_known_offline = true;
        self.config.upsert_remote(entry);
        let _ = self.config.save_default();
        self.overlay = None;
        self.remote_form.clear();
        self.view = CenterView::Fleet;
        self.set_status(
            StatusTone::Info,
            "Remote conductor is offline — click Start Remote to launch.",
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
        self.start_remote_now(entry.name, cx);
    }

    fn spawn_remote_connect(
        &self,
        entry: RemoteConductor,
        epoch: u64,
        from_modal: bool,
        force_start: bool,
    ) {
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = connect_remote_inner(&entry, epoch, force_start, tx.clone()).await;
            let update = match result {
                Ok(RemoteConnectOutcome::Online(entry, client, tunnel)) => {
                    UiUpdate::RemoteConnected {
                        epoch,
                        from_modal,
                        entry,
                        client,
                        tunnel,
                    }
                }
                Ok(RemoteConnectOutcome::Offline(entry)) => UiUpdate::RemoteOffline {
                    epoch,
                    from_modal,
                    entry,
                },
                Ok(RemoteConnectOutcome::BmMissing(entry)) => UiUpdate::RemoteBmMissing {
                    epoch,
                    from_modal,
                    entry,
                },
                Err(e) => UiUpdate::RemoteConnectFailed {
                    epoch,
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
    epoch: u64,
    force_start: bool,
    tx: tokio::sync::mpsc::UnboundedSender<UiUpdate>,
) -> anyhow::Result<RemoteConnectOutcome> {
    let step = |msg: &str| {
        let _ = tx.send(UiUpdate::LoadingStep(epoch, msg.to_owned()));
    };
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
                    step("Starting conductor on remote host…");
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
                    step("Checking remote conductor status…");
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
            step("Opening SSH tunnel…");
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
    step("Verifying conductor health…");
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
