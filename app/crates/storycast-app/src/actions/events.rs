//! Live Conductor SSE event drain, targeted cache invalidation, and state updates.

use super::*;
use bm_protocol::ControlEvent;

impl StorycastApp {
    pub(crate) fn drain_sse_events(&mut self) -> bool {
        let Some(rx) = self.sse_rx.as_mut() else {
            return false;
        };
        let mut changed = false;
        let mut disconnected = false;
        let mut should_refresh = false;
        let mut chapters_dirty = false;
        let mut refresh_open_stages: Option<String> = None;
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    changed = true;
                    match ev {
                        ControlEvent::RunState { state } => {
                            if state != "running" {
                                self.snapshot.conductor_planning = false;
                                self.snapshot.worker_active_stage.clear();
                                self.snapshot.worker_active_counts.clear();
                                self.snapshot.chapter_active_stage.clear();
                                self.snapshot.chapter_active_counts.clear();
                                chapters_dirty = true;
                            }
                            self.snapshot.run_state = state;
                        }
                        ControlEvent::Log(rec) => {
                            if matches!(
                                rec.kind.as_str(),
                                "job.ok" | "job.fail" | "job.stop" | "run.done"
                            ) {
                                self.stats_loaded = false;
                            }
                            let stage =
                                rec.step.as_deref().and_then(state::TaskStage::from_step);
                            let ch_id = rec.chapter.as_ref().map(|c| c.id.clone());
                            let ch_ord = rec
                                .chapter
                                .as_ref()
                                .and_then(|c| {
                                    c.ordinal.or_else(|| {
                                        self.snapshot
                                            .chapters
                                            .iter()
                                            .find(|ch| ch.id == c.id)
                                            .map(|ch| ch.ordinal as u32)
                                    })
                                })
                                .map(|n| n as usize);

                            if rec.kind == "job.run" {
                                if let (Some(alias), Some(st)) = (&rec.worker_alias, stage) {
                                    // WorkerUpdated is the authoritative source for worker_active_counts.
                                    self.fleet_anim.trigger_assign(alias.clone(), st);
                                }
                                if let (Some(ord), Some(st)) = (ch_ord, stage) {
                                    *self
                                        .snapshot
                                        .chapter_active_counts
                                        .entry(ord)
                                        .or_insert(0) += 1;
                                    self.snapshot.chapter_active_stage.insert(ord, st);
                                    self.snapshot.retrying_chapters.remove(&ord);
                                    if let Some(ch) = self
                                        .snapshot
                                        .chapters
                                        .iter_mut()
                                        .find(|c| c.ordinal == ord)
                                    {
                                        ch.active_worker = rec.worker_alias.clone();
                                    }
                                    chapters_dirty = true;
                                }
                                if let Some(cid) = &ch_id {
                                    if matches!(self.overlay, Some(Overlay::ChapterStages(ref m)) if m.chapter_id == *cid)
                                    {
                                        refresh_open_stages = Some(cid.clone());
                                    } else {
                                        self.snapshot.stages_cache.remove(cid);
                                    }
                                }
                                continue;
                            } else if rec.kind == "job.ok" || rec.kind == "job.jump" {
                                if let Some(alias) = &rec.worker_alias {
                                    self.fleet_anim.trigger_finish(alias.clone(), stage, false);
                                }
                                if let Some(cid) = &ch_id {
                                    self.snapshot.composition_cache.remove(cid);
                                    if matches!(self.overlay, Some(Overlay::ChapterStages(ref m)) if m.chapter_id == *cid)
                                    {
                                        refresh_open_stages = Some(cid.clone());
                                    } else {
                                        self.snapshot.stages_cache.remove(cid);
                                    }
                                }
                                if matches!(
                                    rec.step.as_deref(),
                                    Some("digest.assemble" | "render.cast" | "merge.mix")
                                ) {
                                    self.cast_loaded = false;
                                    self.snapshot.segments_cache.clear();
                                }
                                if let Some(ord) = ch_ord {
                                    let left = self
                                        .snapshot
                                        .chapter_active_counts
                                        .get_mut(&ord)
                                        .map(|n| {
                                            *n = n.saturating_sub(1);
                                            *n
                                        })
                                        .unwrap_or(0);
                                    if left == 0 {
                                        self.snapshot.chapter_active_counts.remove(&ord);
                                        self.snapshot.chapter_active_stage.remove(&ord);
                                    }
                                    self.snapshot.retrying_chapters.remove(&ord);
                                    chapters_dirty = true;
                                    let mut needs_refresh = rec.kind == "job.jump";
                                    if let Some(ch) =
                                        self.snapshot.chapters.iter_mut().find(|c| c.ordinal == ord)
                                    {
                                        if left == 0 {
                                            ch.active_worker = None;
                                        }
                                        if rec.kind == "job.ok" {
                                            let step = rec.step.as_deref();
                                            match stage {
                                                Some(state::TaskStage::Crawl) => {
                                                    if matches!(step, Some("crawl.fetch" | "crawl.clean")) {
                                                        ch.crawled = true;
                                                    } else {
                                                        needs_refresh = true;
                                                    }
                                                }
                                                Some(state::TaskStage::Digest) => {
                                                    if step == Some("digest.assemble") {
                                                        ch.digested = true;
                                                    } else {
                                                        needs_refresh = true;
                                                    }
                                                }
                                                Some(state::TaskStage::Speak) => {
                                                    if step == Some("render.speak") {
                                                        if ch.stale_takes > 0 {
                                                            needs_refresh = true;
                                                        } else if ch.total_takes > 0 {
                                                            ch.spoken_takes = (ch.spoken_takes + 1)
                                                                .min(ch.total_takes);
                                                            if ch.spoken_takes >= ch.total_takes
                                                                && ch.failed_takes == 0
                                                            {
                                                                ch.spoken = true;
                                                            }
                                                        } else {
                                                            ch.spoken_takes += 1;
                                                            needs_refresh = true;
                                                        }
                                                    } else if step == Some("render.lines") {
                                                        needs_refresh = true;
                                                    }
                                                    if ch.failed_takes > 0
                                                        || self
                                                            .snapshot
                                                            .chapter_failures
                                                            .contains_key(&ord)
                                                    {
                                                        needs_refresh = true;
                                                    }
                                                }
                                                Some(state::TaskStage::Mix)
                                                    if step == Some("merge.mix") =>
                                                {
                                                    ch.spoken = true;
                                                    ch.mixed = true;
                                                    ch.stale_audio = false;
                                                    ch.stale_takes = 0;
                                                    ch.failed_takes = 0;
                                                    ch.failed_step = None;
                                                    ch.failed_reason = None;
                                                    ch.status = "done".to_owned();
                                                    self.snapshot.chapter_failures.remove(&ord);
                                                    self.snapshot.chapter_retry_errors.remove(&ord);
                                                    needs_refresh = true;
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                    if needs_refresh {
                                        should_refresh = true;
                                    }
                                }
                            } else if rec.kind == "job.fail" || rec.kind == "job.stop" {
                                if let Some(alias) = &rec.worker_alias {
                                    let left = self
                                        .snapshot
                                        .worker_active_counts
                                        .get_mut(alias)
                                        .map(|n| {
                                            *n = n.saturating_sub(1);
                                            *n
                                        })
                                        .unwrap_or(0);
                                    if left == 0 {
                                        self.snapshot.worker_active_counts.remove(alias);
                                        self.snapshot.worker_active_stage.remove(alias);
                                    }
                                    self.fleet_anim.trigger_finish(alias.clone(), stage, true);
                                }
                                if let Some(cid) = &ch_id {
                                    if matches!(self.overlay, Some(Overlay::ChapterStages(ref m)) if m.chapter_id == *cid)
                                    {
                                        refresh_open_stages = Some(cid.clone());
                                    } else {
                                        self.snapshot.stages_cache.remove(cid);
                                    }
                                }
                                if let Some(ord) = ch_ord {
                                    let left = self
                                        .snapshot
                                        .chapter_active_counts
                                        .get_mut(&ord)
                                        .map(|n| {
                                            *n = n.saturating_sub(1);
                                            *n
                                        })
                                        .unwrap_or(0);
                                    if left == 0 {
                                        self.snapshot.chapter_active_counts.remove(&ord);
                                        self.snapshot.chapter_active_stage.remove(&ord);
                                    }
                                    self.snapshot.retrying_chapters.remove(&ord);
                                    self.snapshot
                                        .chapter_failures
                                        .insert(ord, rec.message.clone());
                                    chapters_dirty = true;
                                }
                            } else if rec.kind == "run.plan" || rec.kind == "run.retry" {
                                self.snapshot.conductor_planning = true;
                            } else if rec.kind == "run.plan.ok" || rec.kind == "run.fail" {
                                self.snapshot.conductor_planning = false;
                            } else if rec.kind == "run.done" {
                                self.snapshot.conductor_planning = false;
                                launcher::notify_os("Storycast", &rec.message);
                                should_refresh = true;
                            }
                            if rec.kind == "worker.provision.start"
                                || rec.kind == "worker.provision.step"
                            {
                                if let Some(alias) = &rec.worker_alias {
                                    self.snapshot.worker_states.insert(
                                        alias.clone(),
                                        state::WorkerVisualState::Provisioning,
                                    );
                                }
                            } else if rec.kind == "worker.provision.ok" {
                                if let Some(alias) = &rec.worker_alias {
                                    if self.snapshot.worker_states.get(alias)
                                        == Some(&state::WorkerVisualState::Provisioning)
                                    {
                                        self.snapshot.worker_states.remove(alias);
                                    }
                                }
                            } else if rec.kind == "worker.provision.fail" {
                                if let Some(alias) = &rec.worker_alias {
                                    self.snapshot.worker_states.insert(
                                        alias.clone(),
                                        state::WorkerVisualState::Failed,
                                    );
                                }
                            }
                            let max_y = f32::from(self.fleet_log_scroll.max_offset().height);
                            let cur_y = -f32::from(self.fleet_log_scroll.offset().y);
                            let was_at_bottom = max_y <= 1.0 || (max_y - cur_y) <= 24.0;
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
                        ControlEvent::WorkerUpdated(summary) => {
                            self.workers_sse_seq = self.workers_sse_seq.wrapping_add(1);
                            if summary.online {
                                self.snapshot.worker_states.remove(&summary.alias);
                            }
                            if !summary.online || summary.active_jobs == 0 {
                                self.snapshot.worker_active_counts.remove(&summary.alias);
                                self.snapshot.worker_active_stage.remove(&summary.alias);
                            } else {
                                self.snapshot
                                    .worker_active_counts
                                    .insert(summary.alias.clone(), summary.active_jobs);
                                if let Some(st) = summary
                                    .active_step
                                    .as_deref()
                                    .and_then(state::TaskStage::from_step)
                                {
                                    self.snapshot
                                        .worker_active_stage
                                        .insert(summary.alias.clone(), st);
                                }
                            }
                            if let Some(slot) = self
                                .snapshot
                                .workers
                                .iter_mut()
                                .find(|w| w.worker_id == summary.worker_id)
                            {
                                *slot = summary;
                            } else {
                                // Do not hijack selection if user is inspecting another entity.
                                if self.selected_entity.is_none() {
                                    self.selected_entity =
                                        Some(entity::EntityRef::Worker(summary.worker_id.clone()));
                                }
                                self.snapshot.workers.push(summary);
                            }
                        }
                        ControlEvent::WorkerLeft { worker_id } => {
                            self.workers_sse_seq = self.workers_sse_seq.wrapping_add(1);
                            if let Some(alias) = self
                                .snapshot
                                .workers
                                .iter()
                                .find(|w| w.worker_id == worker_id)
                                .map(|w| w.alias.clone())
                            {
                                self.snapshot.worker_active_counts.remove(&alias);
                                self.snapshot.worker_active_stage.remove(&alias);
                            }
                            self.snapshot.workers.retain(|w| w.worker_id != worker_id);
                        }
                        ControlEvent::ProviderHealth => {
                            self.providers_loaded = false;
                        }
                    }
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if chapters_dirty {
            self.snapshot.bump_chapters_version();
        }
        if disconnected {
            self.sse_rx = None;
            self.snapshot.worker_active_counts.clear();
            self.snapshot.worker_active_stage.clear();
            self.snapshot.chapter_active_counts.clear();
            self.snapshot.chapter_active_stage.clear();
            self.snapshot.conductor_planning = false;
            self.snapshot.worker_states.clear();
            if self.snapshot.conductor_online {
                should_refresh = true;
            }
        }
        if let Some(cid) = refresh_open_stages {
            let epoch = self.refresh_epoch;
            let _ = self.spawn_conductor_task(move |client, tx| async move {
                if let Ok(stages) = client.chapter_stages(&cid).await {
                    let _ = tx.send(UiUpdate::StagesLoaded { epoch, stages });
                }
            });
        }
        if should_refresh {
            self.refresh_from_lock();
        }
        changed
    }
}
