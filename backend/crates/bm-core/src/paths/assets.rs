use super::*;

impl Layout {
    /// The configured take folder, even when its disk is away.
    pub fn audio_configured(&self) -> PathBuf {
        let s = crate::config::Settings::load(&self.settings());
        Self::resolve_dir(&self.work, &s.segments_dir).unwrap_or_else(|| self.data().join("audio"))
    }

    /// Takes held in the workspace until the configured folder is reachable.
    pub fn audio_holding(&self) -> PathBuf {
        self.data().join("audio-holding")
    }

    /// Where rendered takes live now: the configured folder, or the holding
    /// folder while the disk is away or its held takes are still copying back.
    pub fn audio(&self) -> PathBuf {
        let configured = self.audio_configured();
        let holding = self.audio_holding();
        if configured.is_dir() {
            if configured != holding && holding.is_dir() {
                return holding;
            }
            return configured;
        }
        let away = !crate::config::Settings::load(&self.settings())
            .segments_dir
            .trim()
            .is_empty();
        if away || holding.is_dir() {
            return holding;
        }
        configured
    }

    /// Copy held takes home now that its disk is back; true when none remain.
    pub fn sync_holding(&self) -> bool {
        let configured = self.audio_configured();
        let holding = self.audio_holding();
        if !configured.is_dir() {
            return false;
        }
        if configured == holding || !holding.is_dir() {
            return true;
        }
        if !merge_holding(&holding, &configured) {
            return false;
        }
        // Rename before deleting anything: a take written during the copy then
        // lands in a new holding folder, never in the tree being cleaned up.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let synced = self.data().join(format!(
            "audio-holding.synced-{}-{stamp}",
            std::process::id()
        ));
        if std::fs::rename(&holding, &synced).is_err() {
            return false;
        }
        // A take that landed after the first scan is in the renamed tree now.
        if !merge_holding(&synced, &configured) {
            let _ = std::fs::rename(&synced, &holding);
            return false;
        }
        cleanup_synced(&self.data());
        !holding.is_dir()
    }

    /// Whether a configured take folder is not on this machine now.
    pub fn audio_offline(&self) -> bool {
        !crate::config::Settings::load(&self.settings())
            .segments_dir
            .trim()
            .is_empty()
            && !self.audio_configured().is_dir()
    }

    /// Whether work is using the workspace holding folder, not the cache disk.
    pub fn audio_is_holding(&self) -> bool {
        self.audio() != self.audio_configured()
    }

    /// Where finished pairs land: `output/` unless the workspace points
    /// `output_dir` elsewhere.
    pub fn output(&self) -> PathBuf {
        let s = crate::config::Settings::load(&self.settings());
        Self::resolve_dir(&self.work, &s.output_dir).unwrap_or_else(|| self.work.join("output"))
    }

    /// The directory the live `prompts/` tree hangs off: the workspace when it
    pub fn prompts_base(&self) -> PathBuf {
        if let Some(home) = self.adapter_home() {
            return home;
        }
        if self.work.join("prompts").is_dir() {
            self.work.clone()
        } else {
            self.root.clone()
        }
    }

    /// The directory an adapter's own trees hang off, if this checkout carries
    pub fn adapter_home(&self) -> Option<PathBuf> {
        [
            self.work.join(ADAPTERS_DIR).join(&self.adapter),
            self.root.join(ADAPTERS_DIR).join(&self.adapter),
        ]
        .into_iter()
        .find(|p| p.is_dir())
    }

    /// The live `prompts/` tree in force, whole. The fallback is not silence:
    pub fn prompts_dir(&self) -> PathBuf {
        self.prompts_base().join("prompts")
    }

    /// The chapter attribution template. The automatic worker adds its prepared
    pub fn prompt(&self) -> PathBuf {
        self.prompts_dir().join("analyze.txt")
    }

    /// The audio-staging contract. The automatic builder appends the immutable
    pub fn script_prompt(&self) -> PathBuf {
        self.prompts_dir().join("script.txt")
    }

    /// The quote-repair template, asked only when the pre-digest gate finds
    pub fn repair_prompt(&self) -> PathBuf {
        self.prompts_dir().join("repair.txt")
    }

    /// The proofread judge's template: its language and its licence to change
    /// words are the adapter's, not this crate's.
    pub fn repair_judge_prompt(&self) -> PathBuf {
        self.prompts_dir().join("repair-judge.txt")
    }

    /// The chapter-level sound template: the place, the music and the spot
    /// sounds, rendered once over every staged line.
    pub fn sound_prompt(&self) -> PathBuf {
        self.prompts_dir().join("sound.txt")
    }

    /// The pack tree in force: the active workspace's own `assets/` when it
    pub fn assets(&self) -> PathBuf {
        if self.owns_assets() {
            self.work.join("assets")
        } else {
            self.root.join("assets")
        }
    }

    /// Whether the `assets/` tree in force is the **workspace's own** rather
    pub fn owns_assets(&self) -> bool {
        self.work != self.root && self.work.join("assets").is_dir()
    }

    /// The scene map: the rules, the palette and the layer knobs.
    pub fn scene_map(&self) -> PathBuf {
        self.assets().join("scene-map.json")
    }

    /// One layer's clip registry.
    pub fn pool(&self, kind: crate::audio_pool::PoolKind) -> PathBuf {
        self.assets().join(kind.registry())
    }

    /// The directory one layer's clips live in, under `assets/`.
    pub fn pool_dir(&self, kind: crate::audio_pool::PoolKind) -> PathBuf {
        self.assets().join(kind.dir())
    }

    /// The reference clips a book owns: `workspaces/<name>/refs/`.
    pub fn refs(&self) -> PathBuf {
        self.work.join("refs")
    }

    /// The clone manifest a book owns: `workspaces/<name>/voices.json`.
    pub fn voices_manifest(&self) -> PathBuf {
        self.work.join("voices.json")
    }

    /// The sample pool a book owns: `workspaces/<name>/voice-pool.json`. The
    pub fn voice_pool(&self) -> PathBuf {
        self.work.join("voice-pool.json")
    }

    /// The voice packs a book installs: `workspaces/<name>/voices/`.
    pub fn voices_dir(&self) -> PathBuf {
        self.work.join(crate::voices::packs::DIR)
    }

    /// The manifest naming those packs: `workspaces/<name>/voices/packs.json`.
    pub fn voice_packs(&self) -> PathBuf {
        self.voices_dir().join(crate::voices::packs::PACKS_FILE)
    }

    pub fn python_dir(&self) -> PathBuf {
        self.root.join("python")
    }

    /// One engine's own tree: `engines/<name>/`.
    pub fn engine_dir(&self) -> PathBuf {
        self.root.join(ENGINES_DIR).join(&self.engine)
    }

    /// The TTS sidecar binary: `engines/<name>/bm-tts`, at the worker root.
    pub fn tts_binary(&self) -> PathBuf {
        self.engine_dir().join("bm-tts")
    }

    /// The baked model directory: one flat directory, codec included.
    pub fn models_dir(&self) -> PathBuf {
        self.engine_dir().join("models")
    }

    /// The first file the engine's baked model tree is missing, or `None` when
    /// it can load. Cloud engines need no local model. Checks the bake manifest
    /// and the derived voice store; does not hash the weights.
    pub fn missing_tts_model_file(&self) -> Option<String> {
        if crate::voices::store_kind(&self.engine) == crate::voices::VoiceStore::None {
            return None;
        }
        let dir = self.models_dir();
        if !dir.is_dir() {
            return Some("models/".into());
        }
        let manifest = dir.join("manifest.json");
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            return Some("manifest.json".into());
        };
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Some("manifest.json".into());
        };
        let Some(files) = doc.get("files").and_then(|f| f.as_object()) else {
            return Some("manifest.json".into());
        };
        for name in files.keys() {
            if !dir.join(name).is_file() {
                return Some(name.clone());
            }
        }
        if !self.tts_voices().is_file() {
            return Some("voices.json".into());
        }
        None
    }

    /// Where `libonnxruntime.so.1` sits — beside the engine's binary.
    /// versioned filename, or the binary dies at startup with "error while
    /// loading shared libraries".
    pub fn tts_lib_dir(&self) -> PathBuf {
        self.engine_dir()
    }

    /// The G2P dictionary the engine's front end reads, if it has one.
    pub fn tts_dict(&self) -> Option<PathBuf> {
        crate::voices::dictionary(&self.engine).map(|name| self.models_dir().join(name))
    }

    /// The voice store the Rust server reads: the shipped presets *and* every
    pub fn tts_voices(&self) -> PathBuf {
        self.models_dir().join("voices.json")
    }

    /// The sidecar binary to spawn: the engine's provisioned copy first, then
    pub fn sidecar_binary(&self) -> PathBuf {
        [
            self.tts_binary(),
            self.root.join("backend/target/release/bm-tts"),
            self.root.join("backend/target/debug/bm-tts"),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| self.tts_binary())
    }

    /// The binary and argv for the sidecar on this machine.
    pub fn sidecar_command(&self, port: u16, threads: usize) -> (PathBuf, Vec<String>) {
        let models = self.models_dir();
        let mut args: Vec<String> = vec![
            "--models".into(),
            models.display().to_string(),
            // One directory, codec included — see `tools/bake-models.py`.
            "--codec".into(),
            models.display().to_string(),
        ];
        // Only an engine with a declared lexicon is handed one. Passing
        if let Some(dict) = self.tts_dict() {
            args.push("--dict".into());
            args.push(dict.display().to_string());
        }
        args.extend([
            "--voices".into(),
            self.tts_voices().display().to_string(),
            "--port".into(),
            port.to_string(),
            "--bind".into(),
            "127.0.0.1".into(),
        ]);
        // Only when the box asked: `0` is the sidecar's own default, and
        if threads > 0 {
            args.push("--threads".into());
            args.push(threads.to_string());
        }
        // The judge rides the bake's own directory, so a box gets it with the
        // models or not at all — and a box without it still renders, since the
        // sidecar answers `404` and the digest asks nothing.
        let judge = models.join("laya");
        if judge.is_dir() {
            args.push("--judge".into());
            args.push(judge.display().to_string());
        }
        (self.sidecar_binary(), args)
    }

    /// Interpreter for local voice work (enroll now, preview offline): the
    pub fn venv_python(&self) -> Option<PathBuf> {
        [
            self.python_dir().join(".venv/bin/python"),
            self.root.join(".venv/bin/python"),
        ]
        .into_iter()
        .find(|p| p.is_file())
    }
}

/// Copy every held take into `to`; true only when the holding folder is fully
/// represented there, so a partial copy never loses the active tree.
fn merge_holding(from: &std::path::Path, to: &std::path::Path) -> bool {
    let Ok(rd) = std::fs::read_dir(from) else {
        return false;
    };
    let mut complete = true;
    for entry in rd {
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let Ok(kind) = entry.file_type() else {
            complete = false;
            continue;
        };
        if kind.is_dir() {
            if !dst.is_dir() && std::fs::create_dir_all(&dst).is_err() {
                complete = false;
                continue;
            }
            complete &= merge_holding(&src, &dst);
        } else if kind.is_file() {
            if dst.is_file() {
                complete &= same_bytes(&src, &dst);
            } else if !copy_in_place(&src, &dst) {
                complete = false;
            }
        } else {
            complete = false;
        }
    }
    complete
}

fn same_bytes(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::io::Read;
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let (mut ba, mut bb) = ([0u8; 64 * 1024], [0u8; 64 * 1024]);
    loop {
        match (fa.read(&mut ba), fb.read(&mut bb)) {
            (Ok(0), Ok(0)) => return true,
            (Ok(na), Ok(nb)) if na == nb && ba[..na] == bb[..nb] => {}
            _ => return false,
        }
    }
}

/// Copy through a temporary name, so a killed sync never leaves half a take.
/// Remove old finalized holding trees; an open writer from a past sync has
/// long finished by then.
fn cleanup_synced(data: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(data) else {
        return;
    };
    let day_ns = 24 * 60 * 60 * 1_000_000_000u128;
    let old = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos().saturating_sub(day_ns))
        .unwrap_or(0);
    for entry in rd.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(rest) = name.strip_prefix("audio-holding.synced-") else {
            continue;
        };
        let Some((_, stamp)) = rest.split_once('-') else {
            continue;
        };
        if stamp.parse::<u128>().is_ok_and(|t| t < old) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn copy_in_place(from: &std::path::Path, to: &std::path::Path) -> bool {
    let Some(parent) = to.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".sync-{}-{stamp}.part", std::process::id()));
    let copied = std::fs::copy(from, &tmp).is_ok() && std::fs::rename(&tmp, to).is_ok();
    if !copied {
        let _ = std::fs::remove_file(&tmp);
    }
    copied
}
