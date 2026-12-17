use super::*;

/// One `/api/state` payload, already parsed. It is built off the UI task:
/// a whole book's task list is megabytes, and the poll runs every 800 ms.
#[derive(Debug)]
pub(crate) struct StateSnap {
    machines: Vec<Machine>,
    beats: Vec<Heartbeat>,
    tasks: Vec<Task>,
    counts: serde_json::Value,
    stats: WorkerStats,
    dispatch: Option<Dispatch>,
    settings: Option<serde_json::Value>,
    events: Vec<crate::state::EventRecord>,
    pending_deletes: usize,
    model: Option<Box<ModelStatus>>,
}

/// The payload as the server writes it, deserialized straight into the types
/// the panes read: one pass, where the `Value` walk below parses every task,
/// builds a tree of it and then takes it apart again.
#[derive(serde::Deserialize)]
struct RawDoc {
    #[serde(default)]
    tasks: Vec<Task>,
    #[serde(default)]
    machines: Vec<Machine>,
    #[serde(default)]
    beats: Vec<Heartbeat>,
    #[serde(default)]
    counts: serde_json::Value,
    #[serde(default)]
    stats: Option<serde_json::Value>,
    #[serde(default)]
    dispatch: Option<serde_json::Value>,
    #[serde(default)]
    settings: Option<serde_json::Value>,
    #[serde(default)]
    events: Vec<crate::state::EventRecord>,
    #[serde(default)]
    pending_deletes: usize,
    #[serde(default)]
    model: Option<ModelStatus>,
}

impl RawDoc {
    fn into_snap(self) -> StateSnap {
        let RawDoc {
            mut machines,
            mut beats,
            mut tasks,
            counts,
            stats,
            dispatch,
            settings,
            events,
            pending_deletes,
            model,
        } = self;
        // The API serialises HashMaps, whose iteration order is not
        machines.sort_by(|a, b| a.addr.cmp(&b.addr));
        beats.sort_by(|a, b| a.worker_id.cmp(&b.worker_id));
        tasks.sort_by_key(|t| (t.chapter, t.stage));
        StateSnap {
            machines,
            beats,
            tasks,
            counts,
            stats: parse_stats(stats.as_ref()),
            dispatch: parse_dispatch(dispatch.as_ref()),
            settings,
            events,
            pending_deletes,
            model: model.map(Box::new),
        }
    }
}

impl StateSnap {
    /// Take each field out of the payload: no subtree is cloned, and a field
    /// that will not parse lands on its default exactly as it did before. The
    /// fallback for a payload [`RawDoc`] cannot take whole.
    fn from_value(mut v: serde_json::Value) -> Self {
        fn take<T: serde::de::DeserializeOwned + Default>(
            v: &mut serde_json::Value,
            key: &str,
        ) -> T {
            v.get_mut(key)
                .map(std::mem::take)
                .and_then(|slot| serde_json::from_value(slot).ok())
                .unwrap_or_default()
        }
        let mut machines: Vec<Machine> = take(&mut v, "machines");
        let mut beats: Vec<Heartbeat> = take(&mut v, "beats");
        let mut tasks: Vec<Task> = take(&mut v, "tasks");
        // The API serialises HashMaps, whose iteration order is not
        machines.sort_by(|a, b| a.addr.cmp(&b.addr));
        beats.sort_by(|a, b| a.worker_id.cmp(&b.worker_id));
        tasks.sort_by_key(|t| (t.chapter, t.stage));
        let events = v
            .get_mut("events")
            .and_then(|e| e.as_array_mut())
            .map(|list| {
                list.drain(..)
                    .filter_map(|item| serde_json::from_value(item).ok())
                    .collect()
            })
            .unwrap_or_default();
        StateSnap {
            machines,
            beats,
            tasks,
            counts: v.get_mut("counts").map(std::mem::take).unwrap_or_default(),
            stats: parse_stats(v.get("stats")),
            dispatch: parse_dispatch(v.get("dispatch")),
            settings: v.get_mut("settings").map(std::mem::take),
            events,
            pending_deletes: v
                .get("pending_deletes")
                .and_then(|n| n.as_u64())
                .unwrap_or_default() as usize,
            model: v
                .get_mut("model")
                .map(std::mem::take)
                .and_then(|m| serde_json::from_value::<ModelStatus>(m).ok())
                .map(Box::new),
        }
    }
}

/// Parse one `/api/state` body. Blocking: megabytes of JSON on a full book.
pub(crate) fn parse_state(raw: &[u8]) -> Result<StateSnap, String> {
    match serde_json::from_slice::<RawDoc>(raw) {
        Ok(doc) => Ok(doc.into_snap()),
        // A row this build cannot read — an inductor on another version, via
        // `--api` — drops that row here rather than the whole book.
        Err(_) => serde_json::from_slice::<serde_json::Value>(raw)
            .map(StateSnap::from_value)
            .map_err(|e| format!("bad state payload: {e}")),
    }
}

impl StateSnap {
    /// Whether distribution is held. A payload without the field predates it,
    /// and a process boots held, so an absent answer reads as held: never
    /// start what was not running.
    pub(crate) fn held(&self) -> bool {
        self.dispatch.as_ref().map(|d| d.held).unwrap_or(true)
    }

    /// Tasks that may still be writing into a stage folder: a render owns its
    /// takes, a merge reads them and writes the finished pair.
    pub(crate) fn writing(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| {
                matches!(t.stage, bm_proto::Stage::Render | bm_proto::Stage::Merge)
                    && matches!(
                        t.state,
                        bm_proto::TaskState::Assigned | bm_proto::TaskState::Running
                    )
            })
            .count()
    }
}

impl App {
    /// The settings actually in force: the live ones while the inductor
    pub(crate) fn effective_settings(&self) -> serde_json::Value {
        if let Some(live) = &self.settings {
            return live.clone();
        }
        if !self.layout.root.as_os_str().is_empty() {
            // A missing *or* malformed file both land on the defaults, the same
            if let Ok(v) = bm_core::read_json::<serde_json::Value>(&self.layout.settings()) {
                return v;
            }
        }
        serde_json::to_value(bm_core::config::Settings::default()).unwrap_or_default()
    }

    pub(crate) fn setting_u32(&self, key: &str, default: u32) -> u32 {
        self.effective_settings()
            .get(key)
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .unwrap_or(default)
    }

    pub(crate) fn setting_f64(&self, key: &str, default: f64) -> f64 {
        self.effective_settings()
            .get(key)
            .and_then(|v| v.as_f64())
            .unwrap_or(default)
    }

    pub(crate) fn setting_str(&self, key: &str, default: &str) -> String {
        self.effective_settings()
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or(default)
            .to_string()
    }

    /// The engine this run names: the settings value, else the layout's.
    pub(crate) fn engine_name(&self) -> String {
        let named = self.setting_str("engine", "");
        let named = named.trim();
        if named.is_empty() {
            self.layout.engine.clone()
        } else {
            named.to_string()
        }
    }

    /// App-wide ssh defaults from [`App::effective_settings`] (see
    pub(crate) fn ssh_defaults(&self) -> bm_core::config::SshDefaults {
        self.effective_settings()
            .get("ssh")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }

    pub(crate) fn selected_machine(&self) -> Option<Machine> {
        self.machines.get(self.selected).cloned()
    }

    /// Machines to act on for B/R/X: the live registry when the inductor
    pub(crate) fn effective_machines(&self) -> Vec<Machine> {
        if !self.machines.is_empty() {
            return self.machines.clone();
        }
        registry_machines(&self.layout)
    }

    /// Any screen other than the dashboard. Used by the size guard to say when
    pub(crate) fn dialog_open(&self) -> bool {
        !matches!(self.screen, Screen::Normal)
    }

    /// The cast overview's rows, or an empty list before the roster arrives.
    pub(crate) fn cast_rows(&self) -> Vec<CastRow> {
        self.roster.as_ref().map(cast_rows).unwrap_or_default()
    }

    /// Kick off a roster fetch unless one is already in flight.
    pub(crate) fn load_roster(
        &mut self,
        job_tx: &tokio::sync::mpsc::UnboundedSender<Job>,
        http: &reqwest::Client,
    ) {
        // Singleton: every R press queues a ~35s job behind the serial worker,
        if self.roster_loading {
            self.set_status(Level::Warn, "roster reload already running — watch events");
            return;
        }
        self.roster_loading = true;
        self.roster_error = None;
        dispatch(
            self,
            job_tx,
            Job::LoadRoster {
                api: self.api.clone(),
                http: http.clone(),
                layout: self.layout.clone(),
            },
        );
    }

    /// Re-read everything that depends on *which* workspace or profile is
    pub(crate) fn relayout(
        &mut self,
        job_tx: &tokio::sync::mpsc::UnboundedSender<Job>,
        http: &reqwest::Client,
    ) {
        if self.layout.root.as_os_str().is_empty() {
            return;
        }
        let (layout, problem) = bm_core::Layout::resolve_or_root(&self.layout.root);
        self.layout = layout;
        self.profile = bm_core::profile::in_force(&self.layout).ok();
        // Cached file indexes: all of them belong to the workspace that was.
        self.lines = None;
        self.lines_loading = false;
        self.sound = None;
        self.sound_loading = false;
        self.roster = None;
        self.roster_loading = false;
        self.locked_lines.clear();
        // The polled view is per-workspace too, and a switch happens with the
        self.tasks.clear();
        self.counts = serde_json::Value::Null;
        self.settings = None;
        match &problem {
            Some(e) => self.log_at(Level::Warn, format!("workspace pointer: {e}")),
            None => self.log_at(
                Level::Info,
                format!(
                    "now on workspace {} · profile {}",
                    crate::tui::model::workspace_label(&self.layout),
                    crate::tui::model::profile_label(self.profile.as_ref()),
                ),
            ),
        }
        self.load_roster(job_tx, http);
    }

    pub(crate) fn machine_by_addr(&self, addr: &str) -> Option<&Machine> {
        self.machines.iter().find(|m| m.addr == addr)
    }

    /// Fold one parsed `/api/state` snapshot into the screen.
    pub(crate) fn apply_snap(&mut self, snap: StateSnap) {
        let StateSnap {
            machines,
            beats,
            tasks,
            counts,
            stats,
            dispatch,
            settings,
            events,
            pending_deletes,
            model,
        } = snap;
        // Which launched boxes are waiting to be onboarded, read off the note
        self.onboarded.retain(|addr| {
            machines
                .iter()
                .any(|m| &m.addr == addr && bm_core::provision::awaiting_onboard(&m.note))
        });
        self.pending_onboard = machines
            .iter()
            .filter(|m| {
                bm_core::provision::awaiting_onboard(&m.note) && !self.onboarded.contains(&m.addr)
            })
            .cloned()
            .collect();
        self.machines = machines;
        self.beats = beats;
        self.tasks = tasks;
        self.counts = counts;
        self.stats = stats;
        self.dispatch = dispatch;
        self.settings = settings;
        self.pending_deletes = pending_deletes;
        self.model = model.map(|m| *m);
        if self.model.as_ref().is_some_and(|m| m.state.is_ready()) {
            self.model_downloading = false;
        }
        self.ingest_events(events);
        if self.selected >= self.machines.len() {
            self.selected = self.machines.len().saturating_sub(1);
        }
        self.refreshed = Some(Instant::now());
        self.polling = false;
        if self.conn != Conn::Up {
            if matches!(self.conn, Conn::Down(_)) {
                self.log_at(Level::Ok, "inductor reachable again");
            }
            self.conn = Conn::Up;
        }
    }

    /// Fold one raw `/api/state` payload here and now, for a test that already
    /// holds the JSON: the poller's path is `fetch_state` → `apply_snap`.
    #[cfg(test)]
    pub(crate) fn apply_state(&mut self, v: serde_json::Value) {
        self.apply_snap(StateSnap::from_value(v));
    }

    /// Record a failed poll. The message is only logged on the *transition* into
    pub(crate) fn state_failed(&mut self, e: String) {
        self.polling = false;
        if self.conn != Conn::Down(e.clone()) {
            self.log_at(Level::Warn, e.clone());
        }
        self.conn = Conn::Down(e);
    }

    /// Append scheduler events the inductor has not shown us yet.
    pub(crate) fn ingest_events(&mut self, fresh: Vec<crate::state::EventRecord>) {
        let newest = fresh.iter().map(|e| e.id).max();
        // A restarted inductor begins its ids at 0 again. Without this reset the
        if let (Some(newest), Some(last)) = (newest, self.last_event_id) {
            if newest < last {
                self.last_event_id = None;
                self.log_at(Level::Info, "inductor restarted — event stream reset");
            }
        }
        for rec in fresh {
            if self
                .last_event_id
                .map(|last| rec.id <= last)
                .unwrap_or(false)
            {
                continue;
            }
            self.last_event_id = Some(rec.id);
            // The record's own `ts` is epoch seconds on the inductor's clock;
            self.push_log(LogLine {
                level: level_from_str(&rec.level),
                wall: rec.ts,
                text: rec.text,
            });
        }
    }

    /// Whether `--api` names this machine: downloads only fix a local sidecar.
    pub(crate) fn inductor_is_local(&self) -> bool {
        let rest = self
            .api
            .split_once("://")
            .map(|(_, r)| r)
            .unwrap_or(&self.api);
        let hostport = rest.split('/').next().unwrap_or(rest);
        let host = if let Some(stripped) = hostport.strip_prefix('[') {
            stripped.split(']').next().unwrap_or(hostport)
        } else {
            hostport.split(':').next().unwrap_or(hostport)
        };
        matches!(host, "" | "localhost" | "127.0.0.1" | "::1")
    }

    /// A short note when audition reads the workspace holding folder.
    pub(crate) fn cache_note(&self) -> &'static str {
        if self.layout.root.as_os_str().is_empty() || !self.inductor_is_local() {
            return "";
        }
        if !self.layout.audio_is_holding() {
            return "";
        }
        if self.layout.audio_offline() {
            " — cache folder away; using workspace holding"
        } else {
            " — cache is back; held takes still wait in workspace holding"
        }
    }

    /// The local checkout's model state, from disk, environment and settings.
    fn local_model_status(&self) -> Option<ModelStatus> {
        if self.layout.root.as_os_str().is_empty() {
            return None;
        }
        let disk = self.layout.model_status();
        let release = self.setting_str("models_release", "");
        let mut m = bm_core::model::host_view(disk, &release, bm_core::model::hf_token().is_some());
        if self.model_downloading && !m.state.is_ready() {
            m.state = bm_proto::ModelState::Downloading;
            m.detail = None;
        }
        Some(m)
    }

    /// The model state shown in the footer and used to gate local previews.
    pub(crate) fn model_status(&self) -> Option<ModelStatus> {
        if let Some(m) = &self.model {
            let mut m = m.clone();
            if self.model_downloading && !m.state.is_ready() {
                m.state = bm_proto::ModelState::Downloading;
                m.detail = None;
            }
            return Some(m);
        }
        if !self.inductor_is_local() {
            return None;
        }
        self.local_model_status()
    }

    /// `Some` when a voice preview must not start because the model is not
    /// ready. An empty layout and no server model means "no opinion" so tests
    /// and remote layouts keep their old path.
    pub(crate) fn preview_block(&self) -> Option<ModelStatus> {
        if let Some(m) = &self.model {
            if m.blocked() {
                return Some(m.clone());
            }
            if self.inductor_is_local() {
                if let Some(local) = self.local_model_status() {
                    if local.blocked() {
                        return Some(local);
                    }
                }
            }
            return None;
        }
        if !self.inductor_is_local() {
            return None;
        }
        self.local_model_status().filter(|m| m.blocked())
    }

    /// Tell the user why voice preview is blocked and offer the local
    /// download/login action.
    pub(crate) fn offer_missing_model(&mut self) {
        if !self.inductor_is_local() {
            return;
        }
        if !matches!(self.screen, Screen::Pick(_) | Screen::Cast(_)) {
            return;
        }
        let Some(status) = self.local_model_status() else {
            return;
        };
        if !status.blocked() {
            return;
        }
        let engine = self.layout.engine.clone();
        let dir = self.layout.models_dir().display().to_string();
        let missing = status
            .missing
            .clone()
            .unwrap_or_else(|| "models/".to_string());
        let source = self.setting_str("models_release", "");
        let source = source.trim().to_string();
        let hf = bm_core::voices::hf_source(&engine);
        if status.state == bm_proto::ModelState::NeedsLogin && source.is_empty() {
            self.set_status(
                Level::Error,
                format!(
                    "{engine} TTS model needs Hugging Face login — set HF_TOKEN or run `hf auth login` on this host, then press T again"
                ),
            );
            return;
        }
        let label = if !source.is_empty() {
            source.clone()
        } else if let Some(src) = hf {
            if src.gated && bm_core::model::hf_token().is_none() {
                self.set_status(
                    Level::Error,
                    format!(
                        "{engine} TTS model needs Hugging Face login — set HF_TOKEN or run `hf auth login` on this host"
                    ),
                );
                return;
            }
            format!("Hugging Face {}", src.repo)
        } else {
            self.set_status(
                Level::Error,
                format!(
                    "{engine} TTS model missing at {dir} (missing {missing}) — set :release <bucket URL or owner/name> to download it"
                ),
            );
            return;
        };
        let prev = self.screen.clone();
        self.back.push(prev);
        self.screen = Screen::Confirm(Confirm::download_models(&engine, &dir, &missing, &label));
        self.set_status(
            Level::Warn,
            format!(
                "{engine} TTS model is {} — download it? (y/n)",
                status.state.as_str()
            ),
        );
    }

    pub(crate) fn apply(&mut self, ev: Ev) {
        match ev {
            Ev::JobStarted(id) => {
                if let Some(job) = self.background_jobs.iter_mut().find(|job| job.id == id) {
                    job.started.get_or_insert_with(Instant::now);
                }
            }
            Ev::JobProgress { id, text } => {
                if let Some(job) = self.background_jobs.iter_mut().find(|job| job.id == id) {
                    job.activity = text;
                }
            }
            Ev::JobFinished(id) => {
                self.background_jobs.retain(|job| job.id != id);
                // The last catch-up provision finishing is what ends the `B`
                if let Some(i) = self.catchup_jobs.iter().position(|j| *j == id) {
                    self.catchup_jobs.remove(i);
                    if self.catchup_jobs.is_empty() {
                        self.backend_start_outstanding = false;
                    }
                }
            }
            Ev::Log(l) => self.push_log(l),
            Ev::Roster(Ok(r)) => {
                self.roster_loading = false;
                self.roster_error = None;
                self.log_at(
                    Level::Ok,
                    format!(
                        "roster: {} voices · {} speakers · {} ({})",
                        r.voices.len(),
                        r.characters.len(),
                        r.cast.len(),
                        r.source
                    ),
                );
                self.roster = Some(r);
            }
            Ev::Roster(Err(e)) => {
                self.roster_loading = false;
                self.roster_error = Some(e.clone());
                self.log_at(Level::Error, format!("roster: {e}"));
            }
            // The inductor's answer to a manual digest, shown either way. The
            Ev::ManualDigest(Ok(line)) => {
                self.log_at(Level::Ok, format!("manual digest: {line}"));
            }
            Ev::ManualDigest(Err(e)) => {
                self.log_at(Level::Error, format!("manual digest: {e}"));
            }
            Ev::DigestPolicy(Ok(msg)) => self.log_at(Level::Ok, msg),
            Ev::DigestPolicy(Err(e)) => self.log_at(Level::Error, format!("digest policy: {e}")),
            // One provider's model list, for the `L` screen's picker. Stored
            Ev::LlmModels { provider, result } => match result {
                Ok(models) => {
                    self.llm_models = models;
                    self.llm_models_for = provider.clone();
                    if let Screen::Llm(v) = &mut self.screen {
                        v.note = format!(
                            "{} model(s) for {provider} — ↑↓ move · Enter saves",
                            self.llm_models.len()
                        );
                    }
                    self.set_status(
                        Level::Ok,
                        format!(
                            "{provider}: {} model(s) — Enter picks, Esc leaves",
                            self.llm_models.len()
                        ),
                    );
                }
                Err(e) => {
                    if let Screen::Llm(v) = &mut self.screen {
                        v.note = e.clone();
                    }
                    self.set_status(Level::Error, e);
                }
            },
            // The `B` job started a backend: run this range on the first live
            Ev::BackendLive { start, count } => {
                self.pending_enqueue = Some((start, count));
                self.log_at(
                    Level::Info,
                    format!("ch{start}×{count} will enqueue once live"),
                );
            }
            // The `B` job stopped at the backend and handed us the boxes that
            Ev::CatchUp { machines, cancel } => {
                self.pending_catchup = Some((machines, cancel));
            }
            // The record is gone from the cluster, so it goes from the panes
            // now: with the inductor down no poll will come to take it away.
            Ev::MachineDropped { addr } => {
                self.machines.retain(|m| m.addr != addr);
                self.beats.retain(|b| b.addr != addr);
                self.onboarded.remove(&addr);
                self.pending_onboard.retain(|m| m.addr != addr);
                if self.selected >= self.machines.len() {
                    self.selected = self.machines.len().saturating_sub(1);
                }
            }
            Ev::MachineUpdate { addr, state, note } => {
                if let Some(m) = self.machines.iter_mut().find(|m| m.addr == addr) {
                    m.state = state;
                    m.note = note;
                }
            }
            Ev::Lines(res) => {
                self.lines_loading = false;
                match res {
                    Ok(index) => {
                        self.log_at(
                            Level::Info,
                            format!("{} speaker(s) indexed for audition lines", index.len()),
                        );
                        self.lines = Some(index);
                    }
                    // Not fatal: the sample audition still works, only the
                    Err(e) => {
                        self.set_status(
                            Level::Warn,
                            format!("audition lines unavailable: {e} — :current (rendered segments) still plays"),
                        );
                    }
                }
            }
            Ev::Sounds(res) => {
                self.sound_loading = false;
                match res {
                    Ok(data) => {
                        let counts: Vec<String> = bm_core::audio_pool::PoolKind::ALL
                            .iter()
                            .map(|k| format!("{} {}", data.pools[k].len(), k.label()))
                            .collect();
                        self.log_at(
                            Level::Info,
                            format!("sound design loaded: {}", counts.join(" · ")),
                        );
                        self.sound_error = None;
                        self.sound = Some(*data);
                    }
                    // Not fatal to the TUI, fatal to the editor: the screen
                    Err(e) => {
                        self.sound = None;
                        self.sound_error = Some(e.clone());
                        self.log_at(Level::Error, format!("sound design: {e}"));
                    }
                }
            }
            // A fresh account listing. A failed read clears the rows and
            Ev::Cloud(Ok(instances)) => {
                self.cloud_error = None;
                self.cloud = instances;
            }
            Ev::Cloud(Err(e)) => {
                self.cloud.clear();
                self.cloud_error = Some(e);
            }
            Ev::ModelsDownloaded(Ok(msg)) => {
                self.model_downloading = false;
                if self.inductor_is_local() {
                    self.model = self.local_model_status();
                }
                self.log_at(Level::Ok, msg.clone());
                self.set_status(Level::Ok, format!("{msg} — press T again to audition"));
            }
            Ev::ModelsDownloaded(Err(e)) => {
                self.model_downloading = false;
                if self.inductor_is_local() {
                    self.model = self.local_model_status();
                }
                self.log_at(Level::Error, format!("model download failed: {e}"));
                self.set_status(Level::Error, format!("model download failed: {e}"));
            }
            // A poller snapshot, applied the moment it arrives: nothing here
            Ev::PollStart => self.polling = true,
            Ev::State(Ok(snap)) => self.apply_snap(snap),
            Ev::State(Err(e)) => self.state_failed(e),
            Ev::Done(kind) => {
                self.pending = self.pending.saturating_sub(1);
                match kind {
                    DoneKind::StartDone => {
                        // The start *job* is over; the sequence it began may not
                        self.backend_start_outstanding = !self.catchup_jobs.is_empty();
                    }
                    DoneKind::RosterDone => self.roster_loading = false,
                    DoneKind::LinesDone => self.lines_loading = false,
                    DoneKind::SoundsDone => self.sound_loading = false,
                    DoneKind::Op {
                        op,
                        key,
                        ok,
                        voice,
                        audio_b64,
                        line_speaker,
                        line_text,
                    } => {
                        self.inflight.retain(|k| *k != key);
                        if op == Op::PreviewVoice || op == Op::Segment {
                            self.audition = None;
                            // Keep a render for a minute: the same `T` again on
                            // this voice and this sentence replays it instead of
                            // buying another sidecar render.
                            if op == Op::PreviewVoice && ok {
                                if let (Some(v), Some(a)) = (voice.as_ref(), audio_b64.as_ref()) {
                                    self.audition_cache.fill(v, a.clone());
                                }
                            }
                            if ok {
                                if let Screen::Pick(p) = &mut self.screen {
                                    if let Some(v) = voice {
                                        if !p.previewed.contains(&v) {
                                            p.previewed.push(v);
                                        }
                                    }
                                }
                                // A served segment names its sentence: hold it
                                if op == Op::Segment {
                                    if let (Some(speaker), Some(text)) = (line_speaker, line_text) {
                                        let line = crate::tui::audition::AuditionLine {
                                            character: speaker,
                                            text,
                                        };
                                        match &mut self.screen {
                                            Screen::Cast(v) => v.line = Some(line),
                                            Screen::Pick(p) => p.line = Some(line),
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            self.play_audition(ok, audio_b64);
                            if !ok && self.preview_block().is_some() {
                                self.offer_missing_model();
                            }
                        }
                        // A voice write rewrites the cast, so the roster the
                        // picker and the cast screen draw is no longer it.
                        if matches!(op, Op::SwapVoice | Op::ClaimVoice) && ok {
                            self.roster = None;
                        }
                        // The push landed: the takes are re-render material
                        // now, so reclaiming them is one Enter away.
                        if op == Op::Upload && ok {
                            self.screen = Screen::Confirm(Confirm::wipe_segments());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}
