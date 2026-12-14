use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TextKind {
    AddMachine,
    /// Pooled sample: tags come from the filename, the voice auto-rolls.
    AddSample,
    /// Named voice (`path as Name`): manual assignment only, never rotates.
    AddNamed,
    /// Run-config editor (opened with `e` on the run screen): saves range,
    RunConfig,
    /// App-wide ssh defaults (`:sshkey`, `:sshuser`, `:sshport`): save-only
    SshKey,
    SshUser,
    SshPort,
    /// The address workers should dial (`:advertise`): save-only, like the ssh
    Advertise,
    /// GitHub `owner/name` hosting the model artifact (`:release`): save-only.
    ModelsRelease,
    /// GitHub `owner/name` hosting the profile pack (`:packrelease`): save-only.
    PacksRelease,
    /// Render batch size (`:batch`): how many of one chapter's takes a single
    RenderBatch,
    /// The folder finished pairs land in (`:output`): save-only, per workspace.
    OutputDir,
    /// The folder rendered takes live in (`:segments`): save-only, per workspace.
    SegmentsDir,
    /// The author API's manifest URL (`:uploadurl`): save-only, per workspace.
    UploadUrl,
    /// The author API's bearer token (`:uploadkey`): save-only, machine-local.
    UploadKey,
    /// One box's TTS sidecar thread count (`:threads`): the ONNX threads its
    TtsThreads,
    /// Mix levels (`:mix`): story speed plus the two layer volumes, saved to
    Mix,
    /// One sound-design pool entry (`:sound` → `a`): the whole entry as a
    SoundAdd(bm_core::audio_pool::PoolKind),
    /// The same line for an entry already in the pool, carrying its name: the
    SoundEdit(bm_core::audio_pool::PoolKind, String),
    /// One pooled sound's own trim. Empty clears it.
    SoundLevel(bm_core::audio_pool::PoolKind, String),
    Translate,
    CrawlTemplate,
    /// `:import` — `<chapter> <path>`: text the operator supplies instead of a
    Import,
    /// `:workspace` — list, switch or create. Switching only moves the
    Workspace,
    /// `:profile` — list bundles, load one (unpack) or pack the live tree.
    Profile,
    /// `:login` — hand over the console's `accessKeys.csv`. The secret is
    AwsLogin,
    /// `:discover` — the flags for one account read, exactly as the CLI takes
    AwsDiscover,
    /// `:ibx` — the InstaBox workspace key: typed, then proved before stored.
    IbxLogin,
    /// `:` command line: the buffer names a key (`m`) or a word
    Command,
    /// A provider the operator names (`L` → `n`): `<name> <url> [kind]`.
    LlmNew,
    /// One LLM provider's secret key (`L` → `k`): typed, never displayed.
    LlmKey(String),
    /// One provider's base URL (`L` → `u`).
    LlmUrl(String),
    /// One provider's model name (`L` → `m`): typed, or picked from the
    LlmModel(String),
}

impl TextKind {
    /// Whether the buffer is a credential, so nothing echoes it into the
    /// status line after submit.
    pub(crate) fn holds_a_secret(&self) -> bool {
        matches!(self, TextKind::IbxLogin | TextKind::LlmKey(_))
    }
}

/// A single-line editor with a real cursor. The old prompt could only append
#[derive(Debug, Clone)]
pub(crate) struct TextPrompt {
    pub(crate) kind: TextKind,
    pub(crate) title: String,
    pub(crate) hint: String,
    pub(crate) buf: String,
    /// Cursor position in *characters*, never bytes — the data is Vietnamese.
    pub(crate) cursor: usize,
}

impl TextPrompt {
    pub(crate) fn new(kind: TextKind, title: &str, hint: &str, initial: &str) -> Self {
        let buf = initial.to_string();
        let cursor = buf.chars().count();
        TextPrompt {
            kind,
            title: title.to_string(),
            hint: hint.to_string(),
            buf,
            cursor,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.buf.chars().count()
    }

    /// The site the buffer names, if this prompt takes a URL and the buffer
    pub(crate) fn known_site(&self) -> Option<&'static bm_core::crawl::KnownSite> {
        if self.kind != TextKind::CrawlTemplate {
            return None;
        }
        // A template with a `{n}` in it is not a site URL — it is already a
        if self.buf.contains("{n}") {
            return None;
        }
        bm_core::crawl::for_url(&self.buf)
    }

    /// The note to show under the prompt for a recognised URL: which crawler,
    pub(crate) fn known_note(&self) -> Option<String> {
        let site = self.known_site()?;
        let mut s = format!("known site · {} · ", site.host);
        if site.is_crawlable() {
            s.push_str(&format!("crawler {}", site.script));
        } else {
            s.push_str("no bundled crawler");
        }
        s.push_str(&format!(" · {}", site.language));
        if site.url_template.is_empty() && site.is_crawlable() {
            s.push_str(" · no {n} in its URLs: submit empty and set crawl.script");
        }
        if !site.language.starts_with("Vietnamese") {
            // Said here, and only here: a Vietnamese G2P applied to another
            s.push_str(&format!(
                "\nheads up · the voices and the G2P are Vietnamese, so this {} text will \
                 be pronounced against Vietnamese syllable rules — expect it to sound wrong, \
                 not to error.",
                site.language
            ));
        }
        if let Some(c) = site.caveat {
            s.push('\n');
            s.push_str(c);
        }
        Some(s)
    }

    pub(crate) fn byte_at(&self, char_idx: usize) -> usize {
        self.buf
            .char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(self.buf.len())
    }

    pub(crate) fn insert(&mut self, c: char) {
        let b = self.byte_at(self.cursor);
        self.buf.insert(b, c);
        self.cursor += 1;
    }

    pub(crate) fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let (a, b) = (self.byte_at(self.cursor - 1), self.byte_at(self.cursor));
        self.buf.replace_range(a..b, "");
        self.cursor -= 1;
    }

    pub(crate) fn delete(&mut self) {
        if self.cursor >= self.len() {
            return;
        }
        let (a, b) = (self.byte_at(self.cursor), self.byte_at(self.cursor + 1));
        self.buf.replace_range(a..b, "");
    }

    pub(crate) fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub(crate) fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.len());
    }

    pub(crate) fn home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn end(&mut self) {
        self.cursor = self.len();
    }

    pub(crate) fn kill_to_start(&mut self) {
        let b = self.byte_at(self.cursor);
        self.buf.replace_range(..b, "");
        self.cursor = 0;
    }

    pub(crate) fn kill_word(&mut self) {
        while self.cursor > 0 {
            let prev = self.buf.chars().nth(self.cursor - 1).unwrap_or(' ');
            if prev.is_whitespace() {
                self.backspace();
            } else {
                break;
            }
        }
        while self.cursor > 0 {
            let prev = self.buf.chars().nth(self.cursor - 1).unwrap_or(' ');
            if prev.is_whitespace() {
                break;
            }
            self.backspace();
        }
    }

    /// The buffer split at the cursor, for rendering a visible caret.
    pub(crate) fn split(&self) -> (String, String) {
        let b = self.byte_at(self.cursor);
        (self.buf[..b].to_string(), self.buf[b..].to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickStage {
    Character,
    Voice,
}

#[derive(Debug, Clone)]
pub(crate) struct Picker {
    pub(crate) stage: PickStage,
    /// Chosen in step 1; empty until then.
    pub(crate) character: String,
    pub(crate) filter: String,
    pub(crate) cursor: usize,
    pub(crate) scroll: usize,
    /// Voices auditioned this session, so the operator can tell them apart
    pub(crate) previewed: Vec<String>,
    /// The real line the current and candidate voice are A/B'd on. Held here so
    pub(crate) line: Option<AuditionLine>,
    /// Filter focus on step 2: every letter types (t/T included) and the
    pub(crate) filter_focus: bool,
}

impl Picker {
    pub(crate) fn new() -> Self {
        Picker {
            stage: PickStage::Character,
            character: String::new(),
            filter: String::new(),
            cursor: 0,
            scroll: 0,
            previewed: Vec::new(),
            line: None,
            filter_focus: false,
        }
    }
}

/// One entry's removal, and the screen it was asked from.
#[derive(Debug, Clone)]
pub(crate) struct SoundRemoval {
    pub(crate) layer: bm_core::audio_pool::PoolKind,
    pub(crate) name: String,
    pub(crate) view: crate::tui::sound::SoundView,
}

#[derive(Debug, Clone)]
pub(crate) enum ConfirmAction {
    Quit,
    /// Delete the named provider ids. Always explicit ids, never a filter.
    AwsDown {
        /// The cloud the ids belong to: what "terminate" means depends on it.
        provider: bm_core::cloud::Provider,
        ids: Vec<String>,
    },
    Provision {
        addr: String,
        force: bool,
    },
    DropMachine {
        addr: String,
    },
    /// Re-point a machine whose EC2 address drifted at the address the box
    RelinkMachine {
        old_addr: String,
    },
    SwapVoice {
        character: String,
        voice: String,
    },
    /// One speaker keeps `voice`; the other users of it are moved off.
    ClaimVoice {
        character: String,
        voice: String,
    },
    StopBackend,
    Reconcile,
    Rerender,
    Remerge,
    /// Drop the cached takes after an upload: the pushed pairs stay.
    WipeSegments,
    /// Point one stage folder elsewhere: Enter keeps the files where they
    /// are, `m` takes them along first.
    StageDir {
        change: bm_core::stage_dir::StageDirChange,
    },
    /// Fold characters by hand: the first name survives, the rest are
    Merge {
        survivor: String,
        absorbed: Vec<String>,
    },
    /// Take one entry out of a sound-design pool. Carries the view it was
    SoundRemove(SoundRemoval),
    /// Take every row one worker holds back off it. The only release that
    ReleaseWorker {
        worker: String,
        count: usize,
        beating: bool,
        list: TasksView,
    },
    /// Fetch the local TTS model bundle from the configured release.
    DownloadModels,
}

#[derive(Debug, Clone)]
pub(crate) struct Confirm {
    pub(crate) title: String,
    pub(crate) body: Vec<String>,
    pub(crate) action: ConfirmAction,
    pub(crate) danger: bool,
}

impl Confirm {
    /// `:output` / `:segments` after a path was typed: point here only, or
    /// take the files along. Enter is the half that touches nothing.
    pub(crate) fn stage_dir(change: bm_core::stage_dir::StageDirChange) -> Self {
        let entries = std::fs::read_dir(&change.from)
            .map(|d| d.filter_map(|e| e.ok()).count())
            .unwrap_or(0);
        let mut body = vec![
            format!("from  {}", change.from.display()),
            format!("to    {}", change.to.display()),
            String::new(),
        ];
        if entries == 0 {
            body.push("The old folder holds nothing: both answers only decide where".into());
            body.push("the next stage writes.".into());
        } else {
            body.push(format!(
                "Enter keeps the {entries} item(s) where they are; `m` takes them along."
            ));
            body.push("Moving holds the cluster until every file has landed.".into());
        }
        Confirm {
            title: format!("Point the {} folder here?", change.kind.label()),
            danger: false,
            body,
            action: ConfirmAction::StageDir { change },
        }
    }

    /// No local TTS model: ask once before spending a download on it.
    pub(crate) fn download_models(engine: &str, dir: &str, missing: &str, source: &str) -> Self {
        Confirm {
            title: format!("Download the {engine} TTS model?"),
            danger: false,
            body: vec![
                format!("The {engine} TTS model is not installed on this machine."),
                format!("at      {dir} (missing {missing})"),
                format!("source  {source}"),
                String::new(),
                "Enter / y downloads the model bundle now; Esc / n cancels.".into(),
                "The download can be hundreds of MB, then TTS renders again.".into(),
            ],
            action: ConfirmAction::DownloadModels,
        }
    }

    /// Full re-speak behind one Enter: every render back to pending with
    pub(crate) fn rerender() -> Self {
        Confirm {
            title: "Re-render everything?".into(),
            danger: true,
            body: vec![
                "Every render task goes back to pending, with its merge.".into(),
                "Cached segments and finished mp3s are deleted, so every".into(),
                "voice is re-synthesized from scratch — slow and costly.".into(),
                String::new(),
                "For mix-only changes (speed, volumes, effect clips) use".into(),
                ":mix instead: it requeues merges and keeps this cache.".into(),
            ],
            action: ConfirmAction::Rerender,
        }
    }

    /// Requeue every merge behind one Enter: the finished mp3+cues pairs
    pub(crate) fn remerge() -> Self {
        Confirm {
            title: "Re-merge everything?".into(),
            danger: true,
            body: vec![
                "Every merge goes back to pending and the finished".into(),
                "mp3+cues pairs are deleted — they rebuild only as".into(),
                "merges re-run, so nothing is listenable until then.".into(),
                String::new(),
                "The render cache is kept; for a full re-speak use E.".into(),
            ],
            action: ConfirmAction::Remerge,
        }
    }

    /// After a push: the takes can go, the published pairs stay.
    pub(crate) fn wipe_segments() -> Self {
        Confirm {
            title: "Wipe the cached takes?".into(),
            danger: true,
            body: vec![
                "Every `segments-*` folder is deleted; the finished".into(),
                "mp3+cues pairs stay in output/, so the book is still".into(),
                "listenable and a second upload sends nothing.".into(),
                String::new(),
                "A later re-merge or re-render has to speak those lines".into(),
                "again. Enter wipes, Esc keeps them.".into(),
            ],
            action: ConfirmAction::WipeSegments,
        }
    }

    /// Take every row one worker holds back off it — `W` on the ledger.
    pub(crate) fn release_worker(
        worker: String,
        count: usize,
        beating: bool,
        list: TasksView,
    ) -> Self {
        let mut body = vec![
            format!("{count} row(s) held by {worker} go back to the pool."),
            String::new(),
        ];
        if beating {
            body.push("It is still beating, so whatever it has in hand finishes and".into());
            body.push("its report lands stale — and the rows here are offered again,".into());
            body.push("so a take can be spoken twice before the ledger settles.".into());
        } else {
            body.push("It has stopped beating, so nothing is in flight: every row".into());
            body.push("returns exactly as it was — attempts kept, nothing deleted —".into());
            body.push("and is offered to the next box that asks.".into());
        }
        Confirm {
            title: format!("Release everything {worker} holds?"),
            danger: beating,
            body,
            action: ConfirmAction::ReleaseWorker {
                worker,
                count,
                beating,
                list,
            },
        }
    }
}
