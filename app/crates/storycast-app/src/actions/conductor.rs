//! Conductor lifecycle and pipeline transport actions (start, shutdown, run/pause/stop).

use super::*;

impl StorycastApp {
    pub(crate) fn poll_starting_conductor(&mut self) -> bool {
        let Some((mut child, started_at)) = self.starting_conductor.take() else {
            return false;
        };
        if let Ok(Some(status)) = child.try_wait() {
            self.last_start_poll = None;
            self.connecting = None;
            self.snapshot.conductor_connecting = false;
            self.set_status(StatusTone::Error, format!("Conductor exited ({status})."));
            return true;
        }
        let should_poll = self
            .last_start_poll
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(400));
        if should_poll && !self.snapshot_in_flight {
            self.last_start_poll = Some(std::time::Instant::now());
            self.refresh_from_lock();
        }
        if self.snapshot.conductor_online {
            self.last_start_poll = None;
            return true;
        }
        self.starting_conductor = Some((child, started_at));
        false
    }

    pub(crate) fn start_or_refresh_local(&mut self, cx: &mut Context<Self>) {
        if self.remote_client.is_some() {
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        if self
            .active_remote
            .as_ref()
            .is_some_and(|r| r.remote_workspace.is_some())
        {
            self.start_remote_conductor(cx);
            return;
        }
        if self.snapshot.conductor_connecting || self.starting_conductor.is_some() {
            return;
        }
        if self.snapshot.conductor_online {
            self.snapshot.bm_missing = false;
            self.snapshot.bm_missing_msg = None;
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        let Some(ws) = self.active_workspace.clone() else {
            self.set_status(StatusTone::Error, "No workspace open.");
            cx.notify();
            return;
        };
        if matches!(launcher::inspect_lock(&ws.dir), LockStatus::Running(_)) {
            self.snapshot.conductor_connecting = true;
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        let Some(bm_bin) = launcher::find_bm_binary(&self.config.store_dir) else {
            self.snapshot.bm_missing = true;
            self.snapshot.bm_missing_msg = Some(
                "bm is not installed on this device — needed to run a local conductor or worker."
                    .to_owned(),
            );
            self.set_status(
                StatusTone::Error,
                "bm is not installed on this device — click Download bm.",
            );
            cx.notify();
            return;
        };
        self.snapshot.bm_missing = false;
        self.snapshot.bm_missing_msg = None;
        match launcher::spawn_local_conductor(&bm_bin, &self.config.store_dir, &ws.dir) {
            Ok(child) => {
                self.snapshot.conductor_connecting = true;
                self.connecting = Some(state::ConnectingState {
                    label: ws.title,
                    step: "Starting local conductor…".to_owned(),
                    is_remote: false,
                    target_key: ws.descriptor_path.display().to_string(),
                });
                self.set_status(StatusTone::Working, "Starting the conductor…");
                self.last_start_poll = None;
                self.starting_conductor = Some((child, std::time::Instant::now()));
            }
            Err(e) => {
                self.connecting = None;
                self.set_status(StatusTone::Error, format!("Start failed: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn download_bm(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.bm_downloading {
            return;
        }
        self.snapshot.bm_downloading = true;
        self.set_status(StatusTone::Working, "Downloading bm…");
        let tx = self.ui_tx.clone();
        let release_repo = self.config.resolved_config().release_repo;
        let remote = self.active_remote.as_ref().and_then(|r| {
            r.ssh_host
                .clone()
                .filter(|h| !h.trim().is_empty())
                .map(|host| (host, r.ssh_key.clone()))
        });
        match remote {
            Some((host, key)) => {
                std::thread::spawn(move || {
                    let update =
                        match remote_tunnel::install_remote_bm(&host, key.as_deref(), &release_repo) {
                            Ok(msg) => UiUpdate::BmInstallDone { msg },
                            Err(e) => UiUpdate::BmInstallFailed {
                                msg: format!("{e:#}"),
                            },
                        };
                    let _ = tx.send(update);
                });
            }
            None => {
                let store_dir = self.config.store_dir.clone();
                std::thread::spawn(move || {
                    let update = match launcher::install_local_bm(&store_dir, &release_repo) {
                        Ok(msg) => UiUpdate::BmInstallDone { msg },
                        Err(e) => UiUpdate::BmInstallFailed {
                            msg: format!("{e:#}"),
                        },
                    };
                    let _ = tx.send(update);
                });
            }
        }
        cx.notify();
    }

    pub(crate) fn shutdown_conductor_action(&mut self, shutdown_workers: bool, cx: &mut Context<Self>) {
        if !self.spawn_conductor_task(move |client, tx| async move {
            let _ = client.shutdown_conductor(shutdown_workers).await;
            tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            let _ = tx.send(UiUpdate::RefreshConfigured);
        }) {
            return;
        }
        self.snapshot.run_state = "stopping".to_owned();
        self.set_status(StatusTone::Working, "Shutting down Conductor…");
        cx.notify();
    }

    pub(crate) fn run_conductor_action(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let res = match action {
                "resume" => client.resume().await,
                "pause" => client.pause().await,
                "stop" => client.stop().await,
                _ => Ok("idle".to_owned()),
            };
            match res {
                Ok(next) => {
                    let _ = tx.send(UiUpdate::RunState(next));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Action failed: {e:#}"),
                    ));
                    let _ = tx.send(UiUpdate::RefreshConfigured);
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is not running.");
            cx.notify();
            return;
        }
        self.snapshot.run_state = match action {
            "resume" => "running",
            "pause" => "paused",
            "stop" => "stopping",
            _ => "idle",
        }
        .to_owned();
        cx.notify();
    }
}
