//! Inductor lifecycle and pipeline transport actions (start, shutdown, run/pause/stop).

use super::*;

impl StorycastApp {
    pub(crate) fn poll_starting_inductor(&mut self) -> bool {
        let Some((mut child, started_at)) = self.starting_inductor.take() else {
            return false;
        };
        if let Ok(Some(status)) = child.try_wait() {
            self.last_start_poll = None;
            self.snapshot.inductor_connecting = false;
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
        if self.snapshot.inductor_online {
            self.last_start_poll = None;
            return true;
        }
        self.starting_inductor = Some((child, started_at));
        false
    }

    pub(crate) fn start_or_refresh_local(&mut self, cx: &mut Context<Self>) {
        if self.remote_client.is_some() {
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        if self.snapshot.inductor_connecting || self.starting_inductor.is_some() {
            return;
        }
        if self.snapshot.inductor_online {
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
            self.snapshot.inductor_connecting = true;
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        let Some(bm_bin) = launcher::find_bm_binary(&self.config.store_dir) else {
            self.set_status(StatusTone::Error, "bm binary missing.");
            cx.notify();
            return;
        };
        match launcher::spawn_local_inductor(&bm_bin, &self.config.store_dir, &ws.dir) {
            Ok(child) => {
                self.snapshot.inductor_connecting = true;
                self.set_status(StatusTone::Working, "Starting the conductor…");
                self.last_start_poll = None;
                self.starting_inductor = Some((child, std::time::Instant::now()));
            }
            Err(e) => {
                self.set_status(StatusTone::Error, format!("Start failed: {e:#}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn shutdown_inductor_action(&mut self, shutdown_workers: bool, cx: &mut Context<Self>) {
        if !self.spawn_inductor_task(move |client, tx| async move {
            let _ = client.shutdown_inductor(shutdown_workers).await;
            tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            let _ = tx.send(UiUpdate::RefreshConfigured);
        }) {
            return;
        }
        self.snapshot.run_state = "stopping".to_owned();
        self.set_status(StatusTone::Working, "Shutting down Conductor…");
        cx.notify();
    }

    pub(crate) fn run_inductor_action(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let started = self.spawn_inductor_task(move |client, tx| async move {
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
