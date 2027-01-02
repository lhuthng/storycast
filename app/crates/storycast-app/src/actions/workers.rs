//! Worker lifecycle, SSH provisioning, direct admin actions, tuning, and priority chain edits.

mod ssh;

use super::*;

fn parse_fleet_port(addr: &str) -> Option<u16> {
    addr.trim()
        .rsplit_once(':')
        .and_then(|(_, port)| port.trim().parse().ok())
}

fn safe_key(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn pids_path(store_dir: &std::path::Path, key: &str) -> std::path::PathBuf {
    store_dir.join("logs").join(format!("{key}.pids"))
}

pub(super) fn device_worker_pids_path(store_dir: &std::path::Path) -> std::path::PathBuf {
    pids_path(store_dir, "device-worker")
}

fn kill_saved_pids(path: &std::path::Path) {
    for pid in launcher::read_pid_file(path) {
        launcher::terminate_process(pid);
    }
    let _ = std::fs::remove_file(path);
}

fn write_ssh_worker_file(
    path: &std::path::Path,
    pids: &[u32],
    host: &str,
    identity_file: Option<&str>,
) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut text = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    text.push_str(&format!(
        "\nhost={host}\nkey={}\n",
        identity_file.unwrap_or_default()
    ));
    let _ = std::fs::write(path, text);
}

fn read_ssh_worker_meta(path: &std::path::Path) -> (Option<String>, Option<String>) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut host = None;
    let mut key = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("host=") {
            if !value.is_empty() {
                host = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("key=") {
            if !value.is_empty() {
                key = Some(value.to_owned());
            }
        }
    }
    (host, key)
}

fn watch_device_worker(
    pid: u32,
    mut child: std::process::Child,
    log_path: std::path::PathBuf,
    tx: tokio::sync::mpsc::UnboundedSender<UiUpdate>,
) {
    std::thread::spawn(move || {
        let status = child.wait();
        let detail = std::fs::read_to_string(&log_path).unwrap_or_default();
        let tail = detail
            .lines()
            .rev()
            .take(2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        let msg = match status {
            Ok(status) if tail.is_empty() => format!("Worker exited ({status})."),
            Ok(status) => format!("Worker exited ({status}): {tail}"),
            Err(e) => format!("Worker wait failed: {e}"),
        };
        let _ = tx.send(UiUpdate::DeviceWorkerExited { pid, msg });
    });
}

fn stop_ssh_workers_blocking(
    logs_dir: &std::path::Path,
    configured_workers: &[bm_protocol::ConfiguredWorker],
) {
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return;
    };
    let mut files: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("ssh-worker-") && name.ends_with(".pids"))
        })
        .collect();
    files.sort();
    for path in files {
        let (meta_host, meta_key) = read_ssh_worker_meta(&path);
        let alias_key = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("ssh-worker-"))
            .and_then(|name| name.strip_suffix(".pids"))
            .unwrap_or_default()
            .to_owned();
        let configured = configured_workers
            .iter()
            .find(|cw| safe_key(&cw.alias) == alias_key)
            .and_then(|cw| match &cw.kind {
                bm_protocol::WorkerKind::Ssh {
                    host,
                    identity_file,
                    ..
                } => Some((host.clone(), identity_file.clone())),
                bm_protocol::WorkerKind::Local => None,
            });
        let host = meta_host.or_else(|| configured.as_ref().map(|(h, _)| h.clone()));
        let key = meta_key.or_else(|| configured.and_then(|(_, k)| k));
        if let Some(host) = host {
            let _ = launcher::stop_remote_worker(&host, key.as_deref(), "~/bm-worker");
        }
        kill_saved_pids(&path);
    }
}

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
        // When shutting down a saved SSH worker, also kill its PID + child processes from this Mac
        // (the cloud conductor cannot reach private LAN IPs or local SSH key paths).
        let local_ssh_kill = if shutdown {
            let alias = self
                .snapshot
                .workers
                .iter()
                .find(|w| w.worker_id == worker_id || w.alias == worker_id)
                .map(|w| w.alias.clone())
                .unwrap_or_else(|| worker_id.clone());
            self.snapshot
                .configured_workers
                .iter()
                .find(|c| c.alias == alias)
                .and_then(|c| match &c.kind {
                    bm_protocol::WorkerKind::Ssh {
                        host,
                        dir,
                        identity_file,
                    } => Some((
                        host.clone(),
                        dir.clone().unwrap_or_else(|| "~/bm-worker".to_owned()),
                        identity_file.clone(),
                    )),
                    _ => None,
                })
        } else {
            None
        };
        if let Some((host, dir, identity_file)) = local_ssh_kill {
            std::thread::spawn(move || {
                let mut cmd = std::process::Command::new("ssh");
                cmd.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5"]);
                if let Some(key) = identity_file.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                    cmd.args(["-i", key]);
                }
                let escaped_dir = format!("'{}'", dir.replace('\'', "'\\''"));
                let script = format!(
                    "if [ -f {escaped_dir}/worker.pid ]; then \
                       P=$(cat {escaped_dir}/worker.pid); \
                       pkill -TERM -P \"$P\" 2>/dev/null || true; \
                       kill -TERM \"$P\" 2>/dev/null || true; \
                       rm -f {escaped_dir}/worker.pid; \
                     fi"
                );
                let _ = cmd.arg(&host).arg(script).status();
            });
        }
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
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.delete_configured_worker(&alias).await {
                Ok(_) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Ok,
                        format!("Removed saved worker @{alias}."),
                    ));
                    let _ = tx.send(UiUpdate::RefreshConfigured);
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Remove worker @{alias} failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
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

    pub(crate) fn stop_device_worker(&mut self) {
        self.device_worker_gen = self.device_worker_gen.wrapping_add(1);
        if let Some(pid) = self.device_worker_pid.take() {
            launcher::terminate_process(pid);
        }
        kill_saved_pids(&device_worker_pids_path(&self.config.store_dir));
    }

    /// Stops remote SSH workers without blocking the GPUI UI thread.
    pub(crate) fn stop_ssh_workers_async(&mut self) {
        let logs_dir = self.config.store_dir.join("logs");
        let configured_workers = self.snapshot.configured_workers.clone();
        self.rt.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                stop_ssh_workers_blocking(&logs_dir, &configured_workers);
            })
            .await;
        });
    }

    pub(crate) fn stop_ssh_workers(&mut self) {
        let logs_dir = self.config.store_dir.join("logs");
        stop_ssh_workers_blocking(&logs_dir, &self.snapshot.configured_workers);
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
        let Some((join_token, local_addr)) = self
            .snapshot
            .join_info
            .as_ref()
            .map(|i| (i.join_token.clone(), i.local_addr.clone()))
        else {
            self.set_status(StatusTone::Error, "No join token yet — restart Conductor.");
            cx.notify();
            return;
        };
        let store_dir = self.config.store_dir.clone();
        let log_path = store_dir.join("logs").join("device-worker.log");
        let ssh = self
            .active_remote
            .as_ref()
            .and_then(|r| r.ssh_host.clone())
            .filter(|h| !h.trim().is_empty())
            .map(|host| {
                let key = self.active_remote.as_ref().and_then(|r| r.ssh_key.clone());
                (host, key)
            });
        if let Some((host, ssh_key)) = ssh {
            let Some(fleet_port) = parse_fleet_port(&local_addr) else {
                self.set_status(StatusTone::Error, "Conductor fleet address is invalid.");
                cx.notify();
                return;
            };
            self.stop_device_worker();
            let generation = self.device_worker_gen;
            let chatterbox_backend = self.config.chatterbox_backend.clone();
            let tx = self.ui_tx.clone();
            self.rt.spawn(async move {
                let tx_watch = tx.clone();
                let opened = tokio::task::spawn_blocking(
                    move || -> anyhow::Result<(u32, u32)> {
                        let tunnel = crate::remote_tunnel::open_forward_detached(
                            &host,
                            ssh_key.as_deref(),
                            fleet_port,
                        )?;
                        let addr = format!("127.0.0.1:{}", tunnel.port);
                        let token = match launcher::retarget_join_token(&join_token, &addr) {
                            Ok(token) => token,
                            Err(e) => {
                                launcher::terminate_process(tunnel.pid);
                                return Err(e);
                            }
                        };
                        let child = match launcher::spawn_device_worker(
                            &bm_bin,
                            &store_dir,
                            &token,
                            chatterbox_backend.as_deref(),
                        ) {
                            Ok(child) => child,
                            Err(e) => {
                                launcher::terminate_process(tunnel.pid);
                                return Err(e);
                            }
                        };
                        let pid = child.id();
                        watch_device_worker(pid, child, log_path, tx_watch);
                        Ok((pid, tunnel.pid))
                    },
                )
                .await;
                match opened {
                    Ok(Ok((pid, tunnel_pid))) => {
                        let _ = tx.send(UiUpdate::DeviceWorkerStarted {
                            generation,
                            tunnel_pid: Some(tunnel_pid),
                            pid,
                        });
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(UiUpdate::Status(
                            StatusTone::Error,
                            format!("Failed to start worker: {e:#}"),
                        ));
                    }
                    Err(e) => {
                        let _ = tx.send(UiUpdate::Status(
                            StatusTone::Error,
                            format!("Failed to start worker: {e}"),
                        ));
                    }
                }
            });
            self.snapshot.bm_missing = false;
            self.snapshot.bm_missing_msg = None;
            self.add_worker.clear();
            self.overlay = None;
            self.set_status(StatusTone::Working, "Starting worker on this device…");
            cx.notify();
            return;
        }
        self.stop_device_worker();
        match launcher::spawn_device_worker(
            &bm_bin,
            &store_dir,
            &join_token,
            self.config.chatterbox_backend.as_deref(),
        ) {
            Ok(child) => {
                let pid = child.id();
                self.device_worker_pid = Some(pid);
                let _ = launcher::write_pid_file(
                    &device_worker_pids_path(&store_dir),
                    &[pid],
                );
                watch_device_worker(pid, child, log_path, self.ui_tx.clone());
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
