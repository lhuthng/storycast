//! Inductor lifecycle and pipeline transport actions (start, shutdown, run/pause/stop).

use super::*;

impl StorycastApp {
    pub(crate) fn poll_starting_inductor(&mut self) -> bool {
        let Some((mut child, started_at)) = self.starting_inductor.take() else {
            return false;
        };
        let elapsed = started_at.elapsed().as_secs_f32();
        if let Ok(Some(status)) = child.try_wait() {
            self.status_message = Some(format!("Inductor exited ({status})."));
            return true;
        }
        self.refresh_from_lock();
        if self.snapshot.inductor_online {
            self.status_message = None;
            return true;
        }
        if elapsed > 15.0 {
            self.status_message = Some(format!(
                "Starting the inductor · waiting for lock ({elapsed:.0}s)"
            ));
        } else {
            self.status_message = Some(format!("Starting the inductor · {elapsed:.1}s"));
        }
        self.starting_inductor = Some((child, started_at));
        true
    }

    pub(crate) fn start_or_refresh_local(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.inductor_connecting || self.starting_inductor.is_some() {
            return;
        }
        if self.snapshot.inductor_online {
            self.refresh_from_lock();
            cx.notify();
            return;
        }
        let Some(ws) = self.active_workspace.clone() else {
            self.status_message = Some("No workspace open.".to_owned());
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
            self.status_message = Some("bm binary missing.".to_owned());
            cx.notify();
            return;
        };
        match launcher::spawn_local_inductor(&bm_bin, &self.config.store_dir, &ws.dir) {
            Ok(child) => {
                self.snapshot.inductor_connecting = true;
                self.status_tone = StatusTone::Working;
                self.status_message = Some("Starting the inductor…".to_owned());
                self.starting_inductor = Some((child, std::time::Instant::now()));
            }
            Err(e) => {
                self.status_tone = StatusTone::Error;
                self.status_message = Some(format!("Start failed: {e:#}"));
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
        self.set_status(StatusTone::Working, "Shutting down Inductor…");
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
            self.set_status(StatusTone::Error, "Inductor is not running.");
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
