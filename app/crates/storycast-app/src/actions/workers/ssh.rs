//! SSH worker probe, provisioning, Add Worker modal keys, and saved-worker wake.

use super::*;

impl StorycastApp {
    pub(crate) fn check_ssh_form(&mut self, cx: &mut Context<Self>) {
        let host = self.add_worker.host.trim().to_owned();
        if host.is_empty() {
            return;
        }
        let identity_file = {
            let k = self.add_worker.key_path.trim().to_owned();
            if k.is_empty() {
                None
            } else {
                Some(launcher::expand_tilde(&k))
            }
        };
        self.add_worker.test_state = Some(ui::add_worker::HostTestState::Testing);
        let remote_probe = self.active_remote.as_ref().is_some_and(|r| {
            r.ssh_host.as_deref().is_some_and(|h| !h.trim().is_empty())
        });
        if remote_probe {
            let Some(bm_bin) = launcher::find_bm_binary(&self.config.store_dir) else {
                self.add_worker.test_state = Some(ui::add_worker::HostTestState::Err(
                    "bm is not installed on this device.".to_owned(),
                ));
                cx.notify();
                return;
            };
            let store_dir = self.config.store_dir.clone();
            let tx = self.ui_tx.clone();
            self.rt.spawn(async move {
                let res = tokio::task::spawn_blocking(move || {
                    launcher::probe_remote_host(&bm_bin, &store_dir, &host, identity_file.as_deref())
                })
                .await;
                let state = match res {
                    Ok(Ok(probe)) => ui::add_worker::HostTestState::Ok(probe),
                    Ok(Err(e)) => ui::add_worker::HostTestState::Err(format!("{e:#}")),
                    Err(e) => ui::add_worker::HostTestState::Err(format!("probe task failed: {e}")),
                };
                let _ = tx.send(UiUpdate::HostTest(state));
            });
            cx.notify();
            return;
        }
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
        let identity_file = identity_file
            .map(|k| launcher::expand_tilde(&k))
            .filter(|k| !k.is_empty());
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
        let remote = self.active_remote.clone().filter(|r| {
            r.ssh_host.as_deref().is_some_and(|h| !h.trim().is_empty())
        });
        if let Some(remote) = remote {
            let Some(join_info) = self.snapshot.join_info.clone() else {
                self.set_status(StatusTone::Error, "No join token yet — restart Conductor.");
                cx.notify();
                return;
            };
            let Some(fleet_port) = parse_fleet_port(&join_info.local_addr) else {
                self.set_status(StatusTone::Error, "Conductor fleet address is invalid.");
                cx.notify();
                return;
            };
            let Some(bm_bin) = launcher::find_bm_binary(&self.config.store_dir) else {
                self.set_status(
                    StatusTone::Error,
                    "bm is not installed on this device — click Download bm.",
                );
                cx.notify();
                return;
            };
            let store_dir = self.config.store_dir.clone();
            let pids = pids_path(
                &store_dir,
                &format!("ssh-worker-{}", safe_key(&alias_key)),
            );
            let target_host = host.clone();
            let target_key = identity_file.clone();
            let alias_for_task = alias.clone();
            let alias_key_for_task = alias_key.clone();
            let started = self.spawn_conductor_task(move |client, tx| async move {
                let target_host_bg = target_host.clone();
                let target_key_bg = target_key.clone();
                let alias_for_bg = alias_for_task
                    .clone()
                    .unwrap_or_else(|| alias_key_for_task.clone());
                let alias_in_bg = alias_for_bg.clone();
                let res = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
                    kill_saved_pids(&pids);
                    let remote_host = remote.ssh_host.clone().unwrap_or_default();
                    let remote_key = remote
                        .ssh_key
                        .clone()
                        .filter(|k| !k.trim().is_empty())
                        .map(|k| launcher::expand_tilde(&k));
                    let fleet = crate::remote_tunnel::open_forward_detached(
                        &remote_host,
                        remote_key.as_deref(),
                        fleet_port,
                    )?;
                    let reverse = match crate::remote_tunnel::open_reverse_detached(
                        &target_host_bg,
                        target_key_bg.as_deref(),
                        fleet.port,
                    ) {
                        Ok(reverse) => reverse,
                        Err(e) => {
                            launcher::terminate_process(fleet.pid);
                            return Err(e);
                        }
                    };
                    let addr = format!("127.0.0.1:{}", reverse.port);
                    let token = match launcher::retarget_join_token(&join_info.join_token, &addr) {
                        Ok(token) => token,
                        Err(e) => {
                            launcher::terminate_process(fleet.pid);
                            launcher::terminate_process(reverse.pid);
                            return Err(e);
                        }
                    };
                    let report = match launcher::provision_remote_worker(
                        &bm_bin,
                        &store_dir,
                        &target_host_bg,
                        &alias_in_bg,
                        target_key_bg.as_deref(),
                        &token,
                    ) {
                        Ok(report) => report,
                        Err(e) => {
                            launcher::terminate_process(fleet.pid);
                            launcher::terminate_process(reverse.pid);
                            return Err(e);
                        }
                    };
                    write_ssh_worker_file(
                        &pids,
                        &[fleet.pid, reverse.pid],
                        &target_host_bg,
                        target_key_bg.as_deref(),
                    );
                    Ok(report)
                })
                .await;
                match res {
                    Ok(Ok(report)) => {
                        let entry = bm_protocol::ConfiguredWorker {
                            alias: alias_for_task
                                .clone()
                                .unwrap_or_else(|| alias_key_for_task.clone()),
                            kind: bm_protocol::WorkerKind::Ssh {
                                host: target_host,
                                dir: Some("~/bm-worker".to_owned()),
                                identity_file: target_key,
                            },
                        };
                        let _ = client.save_configured_worker(&entry).await;
                        let _ = tx.send(UiUpdate::ProvisionSucceeded {
                            alias: alias_key_for_task,
                            msg: format!("@{alias_for_bg}: {report}"),
                        });
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(UiUpdate::ProvisionFailed {
                            alias: alias_key_for_task,
                            msg: format!("SSH provision failed: {e:#}"),
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(UiUpdate::ProvisionFailed {
                            alias: alias_key_for_task,
                            msg: format!("SSH provision failed: {e}"),
                        });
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

}
