use super::*;

impl Inner {
    /// Repoint one character's voice and invalidate only its cached segments.
    pub fn op_swap_voice(&mut self, character: &str, voice: &str) -> anyhow::Result<String> {
        self.ensure_idle()?;
        self.swap_apply(character, voice)
    }

    /// The swap body, guardless: the exclusive queue's gate has already
    pub(crate) fn swap_apply(&mut self, character: &str, voice: &str) -> anyhow::Result<String> {
        let engine = self.settings.engine.clone();
        // The shipped catalogue is the gate that decides what may be assigned
        let policy = bm_core::voices::effective_policy(&engine);
        let cast_path = self.layout.cast(&engine);
        // Accept either form: the picker sends display names today, but a key is
        let voice = bm_core::voices::resolve_voice_name(&engine, voice);
        let mut cast = bm_core::cast::read_cast(&engine, &cast_path);
        let old = cast.get(character).cloned().unwrap_or_default();
        // Trust rule:
        let declared = policy
            .male
            .iter()
            .chain(&policy.female)
            .chain(&policy.neutral)
            .any(|n| n == &voice);
        let in_use = cast.values().any(|v| v == &voice);
        // Pool samples are vetted at adding (`roster add-sample` / TUI `A`),
        let pooled = bm_core::pool::load_pool(&self.layout.voice_pool()).contains_key(&voice);
        let manifested =
            bm_core::pool::load_manifest(&self.layout.voices_manifest()).contains_key(&voice);
        let admitted = declared || in_use || pooled || manifested;
        if !admitted {
            anyhow::bail!("voice {voice:?} is neither a preset nor an enrolled clone");
        }
        // A swap must be speakable everywhere it will be offered: a clone the
        if !declared && self.layout.tts_voices().is_file() {
            bm_core::pool::bake_missing_voices(&self.layout);
            let want = bm_core::util::fold(&voice);
            let held = bm_core::pool::installed_voices(&self.layout).is_some_and(|names| {
                names
                    .iter()
                    .any(|n| n == &voice || bm_core::util::fold(n) == want)
            });
            if !held {
                // Name the clip the book declared, when there is one: a
                let declared = bm_core::pool::load_manifest(&self.layout.voices_manifest())
                    .get(&voice)
                    .map(|clip| format!(" (this book's clip: {clip})"))
                    .unwrap_or_default();
                anyhow::bail!(
                    "voice {voice:?} is not enrolled in {engine}'s voice store ({}){declared} — :N/:A enrolls a clip from this book's refs/ into that store and :prov pushes it to workers; every render naming it fails on workers until then",
                    self.layout.tts_voices().display()
                );
            }
        }
        if old == voice {
            return Ok(format!(
                "{character} already speaks as {voice} — nothing to do"
            ));
        }
        cast.insert(character.to_string(), voice.clone());
        bm_core::cast::write_cast(&engine, &cast_path, &cast)?;
        // Surgical invalidation: only this speaker's run files (+ the headline
        let (chapters, files) = self.invalidate_character(&engine, character, &old);
        Ok(format!(
            "{character}: {old} -> {voice}; invalidated {files} segment files across {} chapters ({:?}); re-render queued — :prov workers to push the new voices",
            chapters.len(),
            chapters.iter().take(8).collect::<Vec<_>>(),
        ))
    }

    /// Save a new mix and requeue every merge: the finished mp3s were mixed
    pub fn op_remix(
        &mut self,
        speed: Option<f64>,
        effect_volume: Option<f64>,
        music_volume: Option<f64>,
        inject_volume: Option<f64>,
    ) -> anyhow::Result<String> {
        self.ensure_idle()?;
        self.remix_apply(speed, effect_volume, music_volume, inject_volume)
    }

    /// The remix body, guardless — see [`Self::swap_apply`].
    pub(crate) fn remix_apply(
        &mut self,
        speed: Option<f64>,
        effect_volume: Option<f64>,
        music_volume: Option<f64>,
        inject_volume: Option<f64>,
    ) -> anyhow::Result<String> {
        let (speed, fx, music) = match (speed, effect_volume, music_volume) {
            (Some(s), Some(f), Some(m)) => (s, f, m),
            _ => anyhow::bail!("remix needs speed + fx + music volumes"),
        };
        let inj = inject_volume.unwrap_or(self.settings.inject_volume);
        for (v, what, lo, hi) in [
            (speed, "speed", 0.5, 2.0),
            (fx, "fx volume", 0.0, 2.0),
            (music, "music volume", 0.0, 2.0),
            (inj, "inject volume", 0.0, 2.0),
        ] {
            if !v.is_finite() || v < lo || v > hi {
                anyhow::bail!("{what} must be {lo}–{hi}, got {v}");
            }
        }
        self.settings.speed = speed;
        self.settings.effect_volume = fx;
        self.settings.music_volume = music;
        self.settings.inject_volume = inj;
        self.settings.save(&self.layout.settings())?;
        // `adopt = false`: this call *is* a design change, so a merge with no
        let n = self.invalidate_stale_design(false).len();
        Ok(format!(
            "mix saved: speed {speed}, fx {fx}, music {music}, inject {inj}; {n} merge(s) requeued"
        ))
    }

    /// A sound-design write happened outside the scheduler — `:sound` writes the
    pub fn op_sound_changed(&mut self) -> String {
        let n = self.invalidate_stale_design(false).len();
        if n == 0 {
            // Not "everything matches": a chapter with no script cannot be
            return "sound design rechecked: nothing to requeue".into();
        }
        format!("sound design changed: {n} merge(s) requeued")
    }

    /// Reset every task of one stage to pending, dropping finished mp3s for
    fn requeue_stage(&mut self, stage: Stage, detail: &str, now: u64) -> u32 {
        let mut n = 0u32;
        for t in self.tasks.values_mut() {
            if t.stage != stage {
                continue;
            }
            if stage == Stage::Merge {
                // The cues sidecar and any older-titled pair go with the mp3:
                // the merge rebuilds the deliverables under the current title.
                self.layout.drop_chapter_outputs(t.chapter, &[]);
            }
            t.state = TaskState::Pending;
            t.attempts = 0;
            t.clear_holders();
            t.lease_until = None;
            t.detail = detail.into();
            t.updated = now;
            n += 1;
        }
        n
    }

    /// Requeue every merge without touching the mix or the render cache:
    pub(crate) fn remerge_apply(&mut self) -> anyhow::Result<String> {
        let n = self.requeue_stage(Stage::Merge, "requeued: remerge", now_secs());
        self.save();
        Ok(format!("remerge: {n} merge(s) requeued, render cache kept"))
    }

    /// Requeue every render task and its merge, deleting cached segments and
    pub(crate) fn rerender_apply(&mut self) -> anyhow::Result<String> {
        let engine = self.settings.engine.clone();
        let store = bm_core::segments::LocalStore::new(self.layout.clone());
        let mut chapters: Vec<u32> = self
            .tasks
            .values()
            .filter(|t| t.stage == Stage::Render)
            .map(|t| t.chapter)
            .collect();
        chapters.sort_unstable();
        chapters.dedup();
        let now = now_secs();
        for n in &chapters {
            let _ =
                std::fs::remove_dir_all(bm_core::segments::SegmentStore::dir(&store, &engine, *n));
            self.layout.drop_chapter_outputs(*n, &[]);
            for stage in [Stage::Render, Stage::Merge] {
                let key = format!("{stage}:{n}");
                match self.tasks.get_mut(&key) {
                    Some(t) => {
                        t.state = TaskState::Pending;
                        t.attempts = 0;
                        t.clear_holders();
                        t.lease_until = None;
                        t.detail = "requeued: rerender".into();
                        t.updated = now;
                    }
                    None => {
                        let mut t = Task::new(*n, stage);
                        t.updated = now;
                        self.tasks.insert(key, t);
                    }
                }
            }
        }
        self.save();
        Ok(format!(
            "rerender: {} render(s) requeued with their merges",
            chapters.len()
        ))
    }

    /// Drop every cached take, keeping the finished mp3+cues pairs: the
    /// render cache after an upload, when what it can re-make is on the server.
    pub(crate) fn op_wipe_segments(&mut self) -> String {
        let dir = self.layout.audio();
        let mut folders = 0usize;
        let mut takes = 0usize;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let held = std::fs::read_dir(&path)
                    .map(|rd| {
                        rd.filter_map(|e| e.ok())
                            .filter(|e| e.path().is_file())
                            .count()
                    })
                    .unwrap_or(0);
                if std::fs::remove_dir_all(&path).is_ok() {
                    folders += 1;
                    takes += held;
                }
            }
        }
        if folders == 0 {
            return "segments: nothing to wipe — the cache is already empty".into();
        }
        format!("segments wiped: {takes} take(s) in {folders} chapter folder(s) — output kept")
    }

    /// Chapters the auto-push still owes the server, drained by the caller so
    /// the network work happens outside this lock.
    pub(crate) fn take_upload_pending(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.upload_pending)
    }

    /// Record what the chapter index says about a range, before anything is
    pub fn apply_index(&mut self, index: &bm_core::crawl::CrawlIndex) -> usize {
        let mut closed = 0;
        for (n, entry) in index.chapters() {
            if !entry.absent {
                continue;
            }
            // Never overwrite work that exists: a stale index must not erase a
            if self.layout.chapter_txt(*n).is_file() {
                continue;
            }
            let reason = if entry.title.trim().is_empty() {
                "the chapter index has no chapter here".to_string()
            } else {
                entry.title.clone()
            };
            for (stage, detail) in [
                (Stage::Crawl, format!("not on the site: {reason}")),
                (Stage::Digest, "skipped: not on the site".to_string()),
            ] {
                let t = self.ensure_task(*n, stage);
                if t.state != TaskState::Done {
                    t.state = TaskState::Done;
                    t.detail = detail;
                    t.attempts = 0;
                    t.clear_holders();
                    t.lease_until = None;
                    t.updated = now_secs();
                    closed += 1;
                }
            }
        }
        if closed > 0 {
            self.save();
        }
        closed
    }

    /// Close a chapter's crawl because the operator supplied its text.
    pub fn mark_imported(&mut self, n: u32, bytes: usize) -> bool {
        let now = now_secs();
        {
            let t = self.ensure_task(n, Stage::Crawl);
            t.state = TaskState::Done;
            t.attempts = 0;
            t.detail = format!("imported ({bytes} bytes)");
            t.clear_holders();
            t.lease_until = None;
            t.batch.clear();
            t.updated = now;
        }
        let requeued = {
            let d = self.ensure_task(n, Stage::Digest);
            let was = d.state;
            if matches!(was, TaskState::Shelved | TaskState::Failed) {
                d.state = TaskState::Pending;
                d.attempts = 0;
                d.detail = "requeued: text imported".into();
                d.clear_holders();
                d.lease_until = None;
                d.updated = now;
            }
            matches!(was, TaskState::Shelved | TaskState::Failed)
        };
        self.push_event(
            "ok",
            format!(
                "ch{n} imported ({bytes} bytes) — crawl done, digest {}",
                if requeued { "requeued" } else { "queued" }
            ),
        );
        self.save();
        true
    }

    /// Re-authoring the range is also the way to shrink it: pending work for
    /// chapters outside `[start, start+count)` was never asked for, so it goes.
    /// Done rows stay as history, shelved and failed keep their record, and
    /// what is assigned or running finishes on its own.
    pub fn trim_outside_range(&mut self, start: u32, count: u32) -> usize {
        let end = start.saturating_add(count.saturating_sub(1));
        let before = self.tasks.len();
        self.tasks.retain(|_, t| {
            !matches!(t.state, TaskState::Pending) || (start <= t.chapter && t.chapter <= end)
        });
        let dropped = before - self.tasks.len();
        if dropped > 0 {
            self.push_event(
                "ok",
                format!(
                    "trimmed {dropped} pending task(s) outside ch{start}..ch{end} — the range was re-authored"
                ),
            );
            self.save();
        }
        dropped
    }

    /// Enqueue crawl+digest for chapters missing scripts (idempotent).
    pub fn enqueue_translate(&mut self, start: u32, count: u32) -> (usize, usize) {
        let (mut crawls, mut digests) = (0, 0);
        let manual = self.settings.crawl.is_manual();
        let mut needs_import: Vec<u32> = Vec::new();
        for n in start..start + count {
            if !self.layout.chapter_txt(n).is_file() {
                if manual {
                    needs_import.push(n);
                } else {
                    let t = self.ensure_task(n, Stage::Crawl);
                    if t.state == TaskState::Pending {
                        crawls += 1;
                    }
                }
            }
            if !self.layout.script(n).is_file() {
                // A digest is only offered once its crawl reads Done — and a
                if self.layout.chapter_txt(n).is_file() {
                    let c = self.ensure_task(n, Stage::Crawl);
                    if c.state == TaskState::Pending {
                        c.state = TaskState::Done;
                        c.updated = now_secs();
                    }
                }
                let t = self.ensure_task(n, Stage::Digest);
                if t.state == TaskState::Pending {
                    digests += 1;
                }
            }
        }
        if !needs_import.is_empty() {
            // Named, not counted: the operator's next move is `:import` with a
            let shown: Vec<String> = needs_import
                .iter()
                .take(12)
                .map(|n| format!("ch{n}"))
                .collect();
            self.push_event(
                "warn",
                format!(
                    "manual crawl: {} chapter(s) need text — `:import` a file for {}{}",
                    needs_import.len(),
                    shown.join(", "),
                    if needs_import.len() > shown.len() {
                        " …"
                    } else {
                        ""
                    }
                ),
            );
        }
        self.save();
        (crawls, digests)
    }
}
