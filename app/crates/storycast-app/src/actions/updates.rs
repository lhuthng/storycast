//! Async `UiUpdate` channel drain applying background task results onto `StorycastApp`.

use super::*;

impl StorycastApp {
    pub(crate) fn drain_ui_updates(&mut self) -> bool {
        let mut changed = false;
        while let Ok(upd) = self.ui_rx.try_recv() {
            changed = true;
            match upd {
                UiUpdate::HostTest(state) => self.add_worker.test_state = Some(state),
                UiUpdate::LoadingStep(epoch, msg) => {
                    if epoch == self.refresh_epoch {
                        if let Some(conn) = self.connecting.as_mut() {
                            conn.step = msg;
                        }
                    }
                }
                UiUpdate::Status(tone, msg) => self.set_status(tone, msg),
                UiUpdate::ChaptersError { epoch, msg } => {
                    if epoch == self.refresh_epoch && !self.is_cutting_connection() {
                        self.set_status(StatusTone::Error, msg);
                    }
                }
                UiUpdate::ProvisionFailed { alias, msg } => {
                    self.snapshot
                        .worker_states
                        .insert(alias, state::WorkerVisualState::Failed);
                    self.set_status(StatusTone::Error, msg);
                }
                UiUpdate::ProvisionSucceeded { alias, msg } => {
                    if self.snapshot.worker_states.get(&alias)
                        == Some(&state::WorkerVisualState::Provisioning)
                    {
                        self.snapshot.worker_states.remove(&alias);
                    }
                    self.set_status(StatusTone::Ok, msg);
                    self.refresh_from_lock();
                }
                UiUpdate::RetryFinished(ordinal) => {
                    self.snapshot.retrying_chapters.remove(&ordinal);
                    self.snapshot.chapter_retry_errors.remove(&ordinal);
                    self.snapshot.bump_chapters_version();
                }
                UiUpdate::RetryFailed { ordinal, msg } => {
                    self.snapshot.retrying_chapters.remove(&ordinal);
                    self.snapshot
                        .chapter_retry_errors
                        .insert(ordinal, msg.clone());
                    self.snapshot.bump_chapters_version();
                    self.set_status(StatusTone::Error, msg);
                    self.refresh_from_lock();
                }
                UiUpdate::DeviceWorkerStarted {
                    generation,
                    tunnel_pid,
                    pid,
                } => {
                    if generation == self.device_worker_gen {
                        self.device_worker_pid = Some(pid);
                        let path = workers::device_worker_pids_path(&self.config.store_dir);
                        let mut pids = vec![pid];
                        if let Some(tunnel_pid) = tunnel_pid {
                            pids.push(tunnel_pid);
                        }
                        let _ = launcher::write_pid_file(&path, &pids);
                        self.snapshot.bm_missing = false;
                        self.snapshot.bm_missing_msg = None;
                        self.add_worker.clear();
                        self.overlay = None;
                        self.set_status(StatusTone::Working, "Starting worker on this device…");
                    } else {
                        launcher::terminate_process(pid);
                        if let Some(tunnel_pid) = tunnel_pid {
                            launcher::terminate_process(tunnel_pid);
                        }
                    }
                }
                UiUpdate::DeviceWorkerExited { pid, msg } => {
                    if self.device_worker_pid == Some(pid) {
                        self.device_worker_pid = None;
                        self.set_status(StatusTone::Error, msg);
                    }
                }
                UiUpdate::RefreshConfigured => self.refresh_from_lock(),
                UiUpdate::SnapshotLoaded(data) => self.apply_fetched_snapshot(*data),
                UiUpdate::PreflightLoaded(report) => {
                    self.snapshot.preflight = Some(report);
                }
                UiUpdate::LocalStoreStats {
                    bm_path,
                    preview_bytes,
                } => {
                    self.cached_bm_path = bm_path;
                    self.cached_preview_bytes = preview_bytes;
                }
                UiUpdate::CastIndexLoaded {
                    epoch,
                    characters,
                    voices,
                } => {
                    if epoch == self.refresh_epoch {
                        self.cast_loaded = true;
                        self.cast_loading = false;
                        self.snapshot.characters = characters;
                        self.snapshot.voices = voices;
                        if self.selected_character_id.is_none() {
                            if let Some(first) =
                                self.snapshot.characters.first().map(|c| c.id.clone())
                            {
                                self.selected_character_id = Some(first.clone());
                                self.fetch_initial_segments_for(first);
                            }
                        }
                    }
                }
                UiUpdate::VoicesLoaded { epoch, voices } => {
                    if epoch == self.refresh_epoch {
                        self.snapshot.voices = voices;
                        if let Some(Overlay::VoiceStudio(m)) = self.overlay.as_mut() {
                            if m.selected_pack.is_none() {
                                m.selected_pack =
                                    self.snapshot.voices.first().map(|v| v.pack.clone());
                            }
                        }
                    }
                }
                UiUpdate::PacksLoaded { epoch, packs } => {
                    if epoch == self.refresh_epoch {
                        self.packs_loaded = true;
                        self.packs_loading = false;
                        self.snapshot.packs = packs;
                    }
                }
                UiUpdate::ScriptsLoaded { epoch, scripts } => {
                    if epoch == self.refresh_epoch {
                        self.scripts_loaded = true;
                        self.scripts_loading = false;
                        self.snapshot.scripts = scripts;
                    }
                }
                UiUpdate::PackInstalled { kind, id } => {
                    self.packs_loaded = false;
                    self.set_status(
                        StatusTone::Ok,
                        format!("Installed {} pack {id}.", kind.as_str()),
                    );
                    self.refresh_from_lock();
                    self.fetch_preflight();
                }
                UiUpdate::SettingsSaved(settings) => {
                    self.snapshot.settings = settings;
                    self.ws_form.sync(&self.snapshot.settings);
                    self.sync_models_form(true);
                    self.set_status(StatusTone::Ok, "Workspace settings saved.");
                    self.fetch_preflight();
                }
                UiUpdate::ProvidersLoaded(providers) => {
                    self.providers = providers;
                    self.providers.sort_by(|a, b| a.id.cmp(&b.id));
                    self.providers_loaded = true;
                    self.providers_loading = false;
                    self.sync_models_form(true);
                    if let Some(picker) = self.model_picker.as_mut() {
                        if picker.provider.is_none() {
                            picker.provider = self.providers.first().map(|p| p.id.clone());
                        }
                    }
                }
                UiUpdate::ProvidersLoadFailed(msg) => {
                    self.providers_loaded = true;
                    self.providers_loading = false;
                    self.set_status(StatusTone::Error, format!("Load providers failed: {msg}"));
                }
                UiUpdate::ProviderSaved(provider) => {
                    self.providers_loading = false;
                    if let Some(slot) = self.providers.iter_mut().find(|p| p.id == provider.id) {
                        *slot = provider;
                    } else {
                        self.providers.push(provider);
                    }
                    self.providers.sort_by(|a, b| a.id.cmp(&b.id));
                    self.provider_form = None;
                    self.settings_input = None;
                    self.provider_delete_error = None;
                    self.set_status(StatusTone::Ok, "Provider saved.");
                }
                UiUpdate::ProviderDeleted(id) => {
                    self.providers.retain(|p| p.id != id);
                    if self
                        .provider_form
                        .as_ref()
                        .is_some_and(|form| {
                            form.editing.as_deref() == Some(id.as_str()) || form.id == id
                        })
                    {
                        self.provider_form = None;
                    }
                    if self
                        .provider_models
                        .as_ref()
                        .is_some_and(|panel| panel.provider_id == id)
                    {
                        self.provider_models = None;
                    }
                    self.provider_delete_error = None;
                    self.set_status(StatusTone::Ok, format!("Deleted provider {id}."));
                }
                UiUpdate::ProviderDeleteFailed { id, msg } => {
                    self.provider_delete_error = Some((id.clone(), msg.clone()));
                    self.set_status(StatusTone::Error, format!("Delete provider failed: {msg}"));
                }
                UiUpdate::ModelsSaved(settings) => {
                    self.snapshot.settings = settings;
                    self.ws_form.sync(&self.snapshot.settings);
                    self.models_form.dirty = false;
                    self.sync_models_form(false);
                    self.set_status(StatusTone::Ok, "Model settings saved.");
                    self.fetch_preflight();
                }
                UiUpdate::ProviderTestDone { id, result } => {
                    if result.ok {
                        let detail = match result.mode.as_str() {
                            "chat" => format!(
                                "chat {} OK in {} ms",
                                result.model.as_deref().unwrap_or("model"),
                                result.latency_ms
                            ),
                            _ => format!(
                                "{} models in {} ms",
                                result.models_count.unwrap_or(0),
                                result.latency_ms
                            ),
                        };
                        self.set_status(StatusTone::Ok, format!("Provider {id}: {detail}"));
                    } else {
                        let model_note = result
                            .model
                            .as_deref()
                            .map(|model| format!(" ({model})"))
                            .unwrap_or_default();
                        self.set_status(
                            StatusTone::Error,
                            format!(
                                "Provider {id}{model_note} test failed: {} {}",
                                result.error_code.as_deref().unwrap_or("error"),
                                result.message.as_deref().unwrap_or("")
                            ),
                        );
                    }
                    self.provider_test = Some((id, result));
                }
                UiUpdate::ProviderModelsLoaded { id, response } => {
                    if let Some(panel) = self.provider_models.as_mut() {
                        if panel.provider_id == id {
                            panel.loading = false;
                            panel.error = None;
                            panel.response = Some(response);
                        }
                    }
                }
                UiUpdate::ProviderModelSearchLoaded(response) => {
                    if let Some(search) = self
                        .provider_form
                        .as_mut()
                        .and_then(|form| form.model_search.as_mut())
                    {
                        search.loading = false;
                        search.error = None;
                        search.warning = response.warning.clone();
                        search.models = response.models;
                    }
                }
                UiUpdate::ProviderModelSearchFailed(msg) => {
                    if let Some(search) = self
                        .provider_form
                        .as_mut()
                        .and_then(|form| form.model_search.as_mut())
                    {
                        search.loading = false;
                        search.error = Some(msg.clone());
                    }
                    self.set_status(
                        StatusTone::Error,
                        format!("Search provider models failed: {msg}"),
                    );
                }
                UiUpdate::ProviderModelsFailed { id, msg } => {
                    if let Some(panel) = self.provider_models.as_mut() {
                        if panel.provider_id == id {
                            panel.loading = false;
                            panel.error = Some(msg.clone());
                        }
                    }
                    self.set_status(StatusTone::Error, format!("Provider models failed: {msg}"));
                }
                UiUpdate::PickerModelsLoaded { provider, response } => {
                    if let Some(picker) = self.model_picker.as_mut() {
                        if picker.provider.as_deref() == Some(provider.as_str()) {
                            picker.loading = false;
                            picker.error = None;
                            picker.warning = response.warning.clone();
                            picker.models = response.models;
                        }
                    }
                }
                UiUpdate::PickerModelsFailed { provider, msg } => {
                    if let Some(picker) = self.model_picker.as_mut() {
                        if picker.provider.as_deref() == Some(provider.as_str()) {
                            picker.loading = false;
                            picker.error = Some(msg.clone());
                        }
                    }
                    self.set_status(StatusTone::Error, format!("Model search failed: {msg}"));
                }
                UiUpdate::ProviderHealthCleared => {
                    self.provider_test = None;
                    self.providers_loaded = false;
                    self.providers_loading = false;
                    self.set_status(StatusTone::Ok, "Provider health flags cleared.");
                }
                UiUpdate::StatsLoaded(stats) => {
                    self.stats = Some(stats);
                    self.stats_loaded = true;
                    self.stats_loading = false;
                    self.stats_last_refresh = Some(std::time::Instant::now());
                }
                UiUpdate::StatsLoadFailed(msg) => {
                    self.stats_loading = false;
                    self.stats_loaded = true;
                    self.stats_last_refresh = Some(std::time::Instant::now());
                    self.set_status(StatusTone::Error, format!("Load stats failed: {msg}"));
                }
                UiUpdate::RunState(next) => self.snapshot.run_state = next,
                UiUpdate::WorkerUpdated(updated) => {
                    if let Some(slot) = self
                        .snapshot
                        .workers
                        .iter_mut()
                        .find(|w| w.worker_id == updated.worker_id)
                    {
                        *slot = updated;
                    }
                }
                UiUpdate::SegmentsLoaded { epoch, page } => {
                    if epoch == self.refresh_epoch {
                        self.segments_loading = false;
                        self.snapshot
                            .segments_cache
                            .insert(page.character_id.clone(), page.clone());
                        if self.selected_character_id.as_deref()
                            == Some(page.character_id.as_str())
                        {
                            self.snapshot.segments = Some(page);
                        }
                    }
                }
                UiUpdate::SegmentsAppended { epoch, page } => {
                    if epoch == self.refresh_epoch {
                        if let Some(cur) = self.snapshot.segments.as_mut() {
                            if cur.character_id == page.character_id {
                                cur.items.extend(page.items);
                                cur.next_cursor = page.next_cursor;
                                cur.total = page.total;
                                self.snapshot
                                    .segments_cache
                                    .insert(cur.character_id.clone(), cur.clone());
                            }
                        }
                    }
                }
                UiUpdate::CompositionLoaded { epoch, composition } => {
                    if epoch == self.refresh_epoch {
                        let cid = composition.chapter.id.clone();
                        self.snapshot.composition_cache.insert(cid.clone(), composition);
                        if let Some(Overlay::ChapterComposition(m)) = self.overlay.as_mut() {
                            if m.chapter_id == cid {
                                m.loading = false;
                            }
                        }
                    }
                }
                UiUpdate::CompositionFailed { chapter_id, msg } => {
                    if let Some(Overlay::ChapterComposition(m)) = self.overlay.as_mut() {
                        if m.chapter_id == chapter_id {
                            m.loading = false;
                        }
                    }
                    self.set_status(StatusTone::Error, msg);
                }
                UiUpdate::StagesLoaded { epoch, stages } => {
                    if epoch == self.refresh_epoch {
                        let cid = stages.chapter_id.clone();
                        self.snapshot.stages_cache.insert(cid.clone(), stages);
                        if let Some(Overlay::ChapterStages(m)) = self.overlay.as_mut() {
                            if m.chapter_id == cid {
                                m.loading = false;
                            }
                        }
                    }
                }
                UiUpdate::StagesFailed { chapter_id, msg } => {
                    if let Some(Overlay::ChapterStages(m)) = self.overlay.as_mut() {
                        if m.chapter_id == chapter_id {
                            m.loading = false;
                        }
                    }
                    self.set_status(StatusTone::Error, msg);
                }
                UiUpdate::ManualPromptLoaded { prompt } => {
                    if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
                        m.loading = false;
                        m.selected_part = prompt.selected_part;
                        m.single_chunk = prompt.single_chunk;
                        let n = prompt.chunks.len();
                        if m.answers.len() != n {
                            m.answers = vec![String::new(); n];
                        }
                        if m.active_chunk >= n {
                            m.active_chunk = 0;
                        }
                        m.prompt = Some(prompt);
                    }
                }
                UiUpdate::ManualPromptFailed { msg } => {
                    if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
                        m.loading = false;
                        m.error = Some(msg);
                    }
                }
                UiUpdate::ManualSubmitDone { chapter_id, resp } => {
                    self.snapshot.stages_cache.remove(&chapter_id);
                    self.snapshot.composition_cache.remove(&chapter_id);
                    self.set_status(
                        StatusTone::Ok,
                        format!("Saved manual {} ({})", resp.step, resp.contract),
                    );
                    self.refresh_from_lock();
                    let mut reload_parts = false;
                    if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
                        m.submitting = false;
                        m.error = None;
                        m.success = Some(format!(
                            "Accepted & saved {} for {}. You can close this window or resume the run.",
                            resp.contract, resp.unit
                        ));
                        if m.prompt.as_ref().is_some_and(|p| p.part_job) {
                            m.answers.clear();
                            reload_parts = true;
                        }
                    }
                    if reload_parts {
                        self.reload_manual_prompt_inner();
                    }
                }
                UiUpdate::ManualSubmitFailed { msg } => {
                    if let Some(Overlay::ManualStep(m)) = self.overlay.as_mut() {
                        m.submitting = false;
                        m.error = Some(msg);
                    }
                }
                UiUpdate::RetakeDone { chapter_id, msg } => {
                    self.snapshot.composition_cache.remove(&chapter_id);
                    self.snapshot.stages_cache.remove(&chapter_id);
                    self.snapshot.segments_cache.clear();
                    self.cast_loaded = false;
                    self.set_status(StatusTone::Ok, msg);
                    self.refresh_from_lock();
                }
                UiUpdate::AuditionReady {
                    line_key,
                    gen,
                    path,
                    duration,
                } => {
                    if self.snapshot.audition_line.as_deref() == Some(line_key.as_str()) {
                        self.snapshot.audition_line = None;
                    }
                    self.player.finish_load(gen, path, duration);
                }
                UiUpdate::AuditionFailed { line_key, gen, msg } => {
                    if self.snapshot.audition_line.as_deref() == Some(line_key.as_str()) {
                        self.snapshot.audition_line = None;
                    }
                    self.player.fail_load(gen, msg.clone());
                    self.set_status(StatusTone::Error, msg);
                }
                UiUpdate::VoiceStudioImpactReady {
                    character_id,
                    voice,
                    impact,
                } => {
                    if let Some(Overlay::VoiceStudio(m)) = self.overlay.as_mut() {
                        if m.character_id.as_deref() == Some(character_id.as_str())
                            && m.selected_voice.as_deref() == Some(voice.as_str())
                        {
                            m.impact = Some(impact);
                            m.loading_impact = false;
                        }
                    }
                }
                UiUpdate::CastMergeImpactReady {
                    from_id,
                    into_id,
                    impact,
                } => {
                    if let Some(Overlay::CastMerge(m)) = self.overlay.as_mut() {
                        if m.from_id == from_id
                            && m.selected_into.as_deref() == Some(into_id.as_str())
                        {
                            m.impact = Some(impact);
                            m.loading_impact = false;
                        }
                    }
                }
                UiUpdate::CastApplied(msg) => {
                    self.overlay = None;
                    self.cast_loaded = false;
                    self.snapshot.segments_cache.clear();
                    self.snapshot.composition_cache.clear();
                    self.set_status(StatusTone::Ok, msg);
                    self.refresh_from_lock();
                }
                UiUpdate::LivePacksLoaded(list) => {
                    let count = list.len();
                    self.snapshot.live_packs = list;
                    self.pack_source = PackSource::LiveR2;
                    self.set_status(
                        StatusTone::Ok,
                        format!("Loaded {count} pack(s) from live R2 registry."),
                    );
                }
                UiUpdate::PackDetailLoaded { key, detail } => {
                    if self.pack_detail_loading.as_deref() == Some(key.as_str()) {
                        self.pack_detail_loading = None;
                    }
                    self.pack_details.insert(key, detail);
                }
                UiUpdate::AudioReady {
                    gen,
                    path,
                    duration,
                } => {
                    self.player.finish_load(gen, path, duration);
                }
                UiUpdate::ScoreReady {
                    gen,
                    score_bytes,
                    duration,
                    base_url,
                    auth_token,
                    cache_dir,
                } => {
                    self.player.finish_load_score(
                        gen,
                        score_bytes,
                        duration,
                        base_url,
                        auth_token,
                        cache_dir,
                    );
                }
                UiUpdate::AudioFailed { gen, msg } => {
                    self.player.fail_load(gen, msg.clone());
                    self.set_status(StatusTone::Error, msg);
                }
                UiUpdate::RemoteConnected {
                    epoch,
                    from_modal,
                    entry,
                    client,
                    tunnel,
                } => {
                    if (from_modal && self.remote_form.connecting)
                        || (!from_modal && epoch == self.refresh_epoch)
                    {
                        self.remote_form.connecting = false;
                        self.attach_remote(entry, client, tunnel);
                    }
                }
                UiUpdate::RemoteOffline {
                    epoch,
                    from_modal,
                    entry,
                } => {
                    if (from_modal && self.remote_form.connecting)
                        || (!from_modal && epoch == self.refresh_epoch)
                    {
                        self.remote_form.connecting = false;
                        self.attach_remote_offline(entry);
                    }
                }
                UiUpdate::RemoteConnectFailed {
                    epoch,
                    from_modal,
                    msg,
                } => {
                    if from_modal {
                        self.remote_form.connecting = false;
                        self.remote_form.error = Some(msg.clone());
                    } else if epoch == self.refresh_epoch {
                        self.connecting = None;
                        self.snapshot.conductor_connecting = false;
                    } else {
                        continue;
                    }
                    self.set_status(StatusTone::Error, format!("Remote connect failed: {msg}"));
                }
                UiUpdate::RemoteWorkspacesFound { host, entries } => {
                    self.remote_form.searching = false;
                    if self.remote_form.ssh_host.trim() == host {
                        self.remote_form.discovered = entries;
                    }
                }
                UiUpdate::RemoteWorkspacesFailed { host, msg } => {
                    self.remote_form.searching = false;
                    if self.remote_form.ssh_host.trim() == host {
                        self.remote_form.error = Some(msg);
                    }
                }
                UiUpdate::RemoteBmMissing {
                    epoch,
                    from_modal,
                    entry,
                } => {
                    if !from_modal && epoch != self.refresh_epoch {
                        continue;
                    }
                    if from_modal {
                        self.remote_form.connecting = false;
                    }
                    self.connecting = None;
                    self.snapshot.conductor_connecting = false;
                    let host = entry
                        .ssh_host
                        .clone()
                        .filter(|h| !h.trim().is_empty())
                        .unwrap_or_else(|| entry.name.clone());
                    self.snapshot.bm_missing = true;
                    self.snapshot.bm_missing_msg = Some(format!(
                        "bm is not installed on {host} — needed to run the conductor or worker."
                    ));
                    self.set_status(
                        StatusTone::Error,
                        format!("bm is not installed on {host} — click Download bm."),
                    );
                }
                UiUpdate::BmInstallDone { msg } => {
                    self.snapshot.bm_missing = false;
                    self.snapshot.bm_downloading = false;
                    self.snapshot.bm_missing_msg = None;
                    self.set_status(
                        StatusTone::Ok,
                        format!("bm installed — click Start to launch. {msg}"),
                    );
                }
                UiUpdate::BmInstallFailed { msg } => {
                    self.snapshot.bm_downloading = false;
                    self.set_status(StatusTone::Error, format!("bm download failed: {msg}"));
                }
            }
        }
        changed
    }

}
