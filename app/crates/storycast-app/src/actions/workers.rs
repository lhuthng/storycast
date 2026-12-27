//! Worker lifecycle, SSH provisioning, direct admin actions, tuning, and priority chain edits.

use super::*;

impl StorycastApp {
    pub(crate) fn connect_worker_action(&mut self, worker_id: String, cx: &mut Context<Self>) {
        self.spawn_conductor_task(move |client, tx| async move {
            if let Err(e) = client.connect_worker(&worker_id).await {
                let _ = tx.send(UiUpdate::Status(
                    StatusTone::Error,
                    format!("Connect failed: {e:#}"),
                ));
            }
        });
        cx.notify();
    }

    pub(crate) fn disconnect_worker_action(
        &mut self,
        worker_id: String,
        shutdown: bool,
        cx: &mut Context<Self>,
    ) {
        self.spawn_conductor_task(move |client, tx| async move {
            match client.disconnect_worker(&worker_id, shutdown).await {
                Ok(()) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Info,
                        if shutdown {
                            "Worker shutting down…".to_owned()
                        } else {
                            "Worker disconnected.".to_owned()
                        },
                    ));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Worker action failed: {e:#}"),
                    ));
                }
            }
        });
        cx.notify();
    }

    pub(crate) fn remove_saved_worker(&mut self, alias: String, cx: &mut Context<Self>) {
        self.spawn_conductor_task(move |client, tx| async move {
            if client.delete_configured_worker(&alias).await.is_ok() {
                let _ = tx.send(UiUpdate::RefreshConfigured);
            }
        });
        cx.notify();
    }

    pub(crate) fn add_local_worker(&mut self, cx: &mut Context<Self>) {
        let started = self.spawn_conductor_task(move |client, tx| async move {
            if let Err(e) = client.spawn_local_worker().await {
                let _ = tx.send(UiUpdate::ProvisionFailed {
                    alias: "local".to_owned(),
                    msg: format!("Failed to start local worker: {e:#}"),
                });
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
            cx.notify();
            return;
        }
        self.snapshot
            .worker_states
            .insert("local".to_owned(), state::WorkerVisualState::Provisioning);
        self.add_worker.clear();
        self.overlay = None;
        self.set_status(StatusTone::Working, "Starting worker on Conductor host…");
        cx.notify();
    }

    pub(crate) fn start_device_worker(&mut self, cx: &mut Context<Self>) {
        let Some(bm_bin) = launcher::find_bm_binary(&self.config.store_dir) else {
            self.snapshot.bm_missing = true;
            self.snapshot.bm_missing_msg = Some(
                "bm is not installed on this device — needed to run a local worker.".to_owned(),
            );
            self.set_status(
                StatusTone::Error,
                "bm is not installed on this device — click Download bm.",
            );
            self.add_worker.clear();
            self.overlay = None;
            cx.notify();
            return;
        };
        let Some(join_token) = self
            .snapshot
            .join_info
            .as_ref()
            .map(|i| i.join_token.clone())
        else {
            self.set_status(StatusTone::Error, "No join token yet — restart Conductor.");
            cx.notify();
            return;
        };
        match launcher::spawn_device_worker(&bm_bin, &self.config.store_dir, &join_token) {
            Ok(_) => {
                self.snapshot.bm_missing = false;
                self.snapshot.bm_missing_msg = None;
                self.add_worker.clear();
                self.overlay = None;
                self.set_status(StatusTone::Working, "Starting worker on this device…");
            }
            Err(e) => {
                self.set_status(
                    StatusTone::Error,
                    format!("Failed to start worker: {e:#}"),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn check_ssh_form(&mut self, cx: &mut Context<Self>) {
        let host = self.add_worker.host.trim().to_owned();
        if host.is_empty() {
            return;
        }
        let identity_file = {
            let k = self.add_worker.key_path.trim().to_owned();
            if k.is_empty() { None } else { Some(k) }
        };
        self.add_worker.test_state = Some(ui::add_worker::HostTestState::Testing);
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let req = bm_protocol::ProbeRequest {
                host,
                identity_file,
            };
            let state = match client.probe_host(&req).await {
                Ok(probe) => ui::add_worker::HostTestState::Ok(probe),
                Err(e) => ui::add_worker::HostTestState::Err(format!("{e:#}")),
            };
            let _ = tx.send(UiUpdate::HostTest(state));
        });
        if !started {
            self.add_worker.test_state = Some(ui::add_worker::HostTestState::Err(
                "Conductor is offline.".to_owned(),
            ));
        }
        cx.notify();
    }

    pub(crate) fn submit_ssh_form(&mut self, cx: &mut Context<Self>) {
        let host = self.add_worker.host.trim().to_owned();
        if host.is_empty() {
            return;
        }
        let alias = {
            let a = self.add_worker.alias.trim().to_owned();
            if a.is_empty() { None } else { Some(a) }
        };
        let key = {
            let k = self.add_worker.key_path.trim().to_owned();
            if k.is_empty() { None } else { Some(k) }
        };
        self.add_worker.clear();
        self.overlay = None;
        self.provision_ssh(host, alias, key, cx);
    }

    pub(crate) fn handle_add_worker_key(
        &mut self,
        ev: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            self.add_worker.open = false;
            self.overlay = None;
            cx.notify();
            return;
        }
        if self.add_worker.tab != ui::add_worker::AddWorkerTab::Ssh {
            return;
        }
        let accel = ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control;
        if accel && key == "a" {
            self.add_worker.selected_all = true;
            cx.notify();
            return;
        }
        if accel && key == "c" {
            let text = self.add_worker.active_buf().to_owned();
            let _ = launcher::copy_to_clipboard(&text);
            return;
        }
        if accel && key == "v" {
            if let Some(item) = cx.read_from_clipboard() {
                if let Some(text) = item.text() {
                    let clean = text.replace(['\r', '\n'], "");
                    if self.add_worker.selected_all {
                        self.add_worker.active_buf_mut().clear();
                        self.add_worker.selected_all = false;
                    }
                    self.add_worker.active_buf_mut().push_str(&clean);
                    self.add_worker.test_state = None;
                    cx.notify();
                }
            }
            return;
        }
        match key {
            "tab" => self.add_worker.next_field(),
            "enter" => {
                self.submit_ssh_form(cx);
                return;
            }
            "backspace" | "delete" => {
                if self.add_worker.selected_all {
                    self.add_worker.active_buf_mut().clear();
                    self.add_worker.selected_all = false;
                } else {
                    self.add_worker.active_buf_mut().pop();
                }
                self.add_worker.test_state = None;
            }
            _ => {
                if !accel {
                    if let Some(ch) = &ev.keystroke.key_char {
                        if self.add_worker.selected_all {
                            self.add_worker.active_buf_mut().clear();
                            self.add_worker.selected_all = false;
                        }
                        self.add_worker.active_buf_mut().push_str(ch);
                        self.add_worker.test_state = None;
                    }
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn wake_saved_worker_by_alias(&mut self, alias: &str, cx: &mut Context<Self>) {
        let Some(cw) = self
            .snapshot
            .configured_workers
            .iter()
            .find(|c| c.alias == alias)
            .cloned()
        else {
            return;
        };
        match cw.kind {
            bm_protocol::WorkerKind::Local => self.add_local_worker(cx),
            bm_protocol::WorkerKind::Ssh {
                host,
                identity_file,
                ..
            } => self.provision_ssh(host, Some(cw.alias), identity_file, cx),
        }
    }

    fn provision_ssh(
        &mut self,
        host: String,
        alias: Option<String>,
        identity_file: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let alias_key = alias.clone().unwrap_or_else(|| {
            host.split('@')
                .next_back()
                .unwrap_or(&host)
                .split('.')
                .next()
                .unwrap_or("remote")
                .to_owned()
        });
        if self.snapshot.worker_states.get(&alias_key)
            == Some(&state::WorkerVisualState::Provisioning)
        {
            return;
        }
        let host_clone = host.clone();
        let alias_key_clone = alias_key.clone();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client
                .provision_ssh_worker(&host_clone, alias.as_deref(), identity_file.as_deref())
                .await
            {
                Ok(()) => {}
                Err(e) => {
                    let msg = format!("{e:#}");
                    if msg.contains("409") || msg.contains("already provisioning") {
                        let _ = tx.send(UiUpdate::Status(StatusTone::Working, msg));
                    } else {
                        let _ = tx.send(UiUpdate::ProvisionFailed {
                            alias: alias_key_clone,
                            msg: format!("SSH provision failed: {msg}"),
                        });
                    }
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
            cx.notify();
            return;
        }
        self.snapshot
            .worker_states
            .insert(alias_key.clone(), state::WorkerVisualState::Provisioning);
        self.set_status(
            StatusTone::Working,
            format!("Provisioning @{alias_key} on {host}…"),
        );
        cx.notify();
    }

    pub(crate) fn copy_join_command(&mut self, cx: &mut Context<Self>) {
        let Some(info) = &self.snapshot.join_info else {
            self.set_status(StatusTone::Error, "No join token yet — restart Conductor.");
            cx.notify();
            return;
        };
        match launcher::copy_to_clipboard(&info.command) {
            Ok(()) => {
                self.set_status(
                    StatusTone::Ok,
                    format!("Copied join command ({})", info.fleet_addr),
                );
            }
            Err(e) => self.set_status(StatusTone::Error, format!("Copy failed: {e:#}")),
        }
        cx.notify();
    }

    pub(crate) fn worker_direct_action(
        &mut self,
        worker_id: String,
        recheck: bool,
        cx: &mut Context<Self>,
    ) {
        self.spawn_conductor_task(move |client, tx| async move {
            let res = async {
                if let Ok(grant) = client
                    .mint_worker_token(&worker_id, bm_protocol::GrantScope::Admin, Some(120))
                    .await
                {
                    if let Ok(worker) = WorkerClient::from_grant(&grant) {
                        let direct = if recheck {
                            worker.recheck_capabilities().await
                        } else {
                            worker.toggle_drain().await
                        };
                        if let Ok(summary) = direct {
                            return Ok(summary);
                        }
                    }
                }
                if recheck {
                    client.recheck_worker(&worker_id).await
                } else {
                    client.drain_worker(&worker_id).await
                }
            }
            .await;
            match res {
                Ok(updated) => {
                    let _ = tx.send(UiUpdate::WorkerUpdated(updated));
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Ok,
                        if recheck {
                            "Capabilities re-checked.".to_owned()
                        } else {
                            "Worker drain state updated.".to_owned()
                        },
                    ));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Worker action failed: {e:#}"),
                    ));
                }
            }
        });
        cx.notify();
    }

    pub(crate) fn install_worker_engine_action(
        &mut self,
        worker_id: String,
        engine: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let label = self
            .snapshot
            .workers
            .iter()
            .find(|w| w.worker_id == worker_id)
            .map(|w| w.alias.clone())
            .unwrap_or_else(|| worker_id.clone());
        let engine_label = engine.clone().unwrap_or_else(|| "default".to_owned());
        self.spawn_conductor_task(move |client, tx| async move {
            match client
                .install_worker_engine(&worker_id, engine.as_deref())
                .await
            {
                Ok(_) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Ok,
                        format!("Requested @{label} to install engine {engine_label}."),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Engine install failed: {e:#}"),
                    ));
                }
            }
        });
        cx.notify();
    }

    pub(crate) fn update_worker_tuning(
        &mut self,
        worker_id: String,
        max_jobs: Option<u16>,
        auto_off: Option<bm_protocol::AutoOffPolicy>,
        cx: &mut Context<Self>,
    ) {
        let patch = bm_protocol::WorkerPolicyPatch {
            max_jobs,
            auto_off,
            ..Default::default()
        };
        self.spawn_conductor_task(move |client, tx| async move {
            match client::update_worker_policy_with_fallback(&client, &worker_id, &patch).await {
                Ok(updated) => {
                    let _ = tx.send(UiUpdate::WorkerUpdated(updated));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Worker update failed: {e:#}"),
                    ));
                }
            }
        });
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
        self.spawn_conductor_task(move |client, tx| async move {
            match client::update_worker_policy_with_fallback(&client, &worker_id, &patch).await {
                Ok(updated) => {
                    let _ = tx.send(UiUpdate::WorkerUpdated(updated));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Priority Chain update failed: {e:#}"),
                    ));
                }
            }
        });
        cx.notify();
    }
}
