//! Connect Remote Conductor: modal submit, SSH tunnel setup, and activation.

use super::*;

use anyhow::Context as _;
use app_config::RemoteConductor;
use ui::connect_remote::{ConnectMode, RemoteField};

impl StorycastApp {
    pub(crate) fn open_connect_remote(&mut self, cx: &mut Context<Self>) {
        self.remote_form.open();
        self.overlay = Some(Overlay::ConnectRemote);
        self.needs_modal_focus = true;
        cx.notify();
    }

    pub(crate) fn close_connect_remote(&mut self, cx: &mut Context<Self>) {
        self.remote_form.clear();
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
        }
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
        self.spawn_remote_connect(entry, true);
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
        if self.active_remote.as_deref() == Some(entry.name.as_str())
            && self.snapshot.inductor_online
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
        self.spawn_remote_connect(entry, false);
        cx.notify();
    }

    pub(crate) fn disconnect_remote(&mut self, name: String, cx: &mut Context<Self>) {
        if self.active_remote.as_deref() == Some(name.as_str()) {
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
        self.remote_tunnel = None;
        self.remote_client = None;
        self.active_remote = None;
    }

    pub(super) fn attach_remote(
        &mut self,
        entry: RemoteConductor,
        client: InductorClient,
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
        self.active_remote = Some(entry.name.clone());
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

    fn spawn_remote_connect(&self, entry: RemoteConductor, from_modal: bool) {
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = connect_remote_inner(&entry).await;
            let update = match result {
                Ok((client, tunnel)) => UiUpdate::RemoteConnected {
                    from_modal,
                    entry,
                    client,
                    tunnel,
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

async fn connect_remote_inner(
    entry: &RemoteConductor,
) -> anyhow::Result<(InductorClient, Option<SshTunnel>)> {
    let (base_url, tunnel) = if let Some(host) = entry.ssh_host.clone() {
        let remote_port = entry.remote_port.unwrap_or(9876);
        let key = entry.ssh_key.clone().filter(|k| !k.trim().is_empty());
        let tunnel =
            tokio::task::spawn_blocking(move || SshTunnel::open(&host, key.as_deref(), remote_port))
                .await
                .map_err(|e| anyhow::anyhow!("ssh tunnel task failed: {e}"))??;
        let url = format!("http://127.0.0.1:{}", tunnel.local_port());
        (url, Some(tunnel))
    } else {
        (entry.url.clone(), None)
    };
    let client = InductorClient::new(base_url, entry.token.clone())
        .with_context(|| format!("building client for {}", entry.name))?;
    client
        .health()
        .await
        .with_context(|| format!("health check failed for {}", entry.name))?;
    client
        .workspace()
        .await
        .with_context(|| format!("auth/workspace check failed for {}", entry.name))?;
    Ok((client, tunnel))
}
