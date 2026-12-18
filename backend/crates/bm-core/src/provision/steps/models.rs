use super::super::{REMOTE_DIR, TTS_PORT};
use super::*;
use crate::Layout;
use anyhow::Context;
use anyhow::Result;

impl Ssh {
    /// Push the TTS sidecar binary and the shared ONNX Runtime it links.
    pub fn install_tts_runtime(
        &self,
        engine: &str,
        tts_binary: &Path,
        runtime_dir: Option<&Path>,
        live: Option<&tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> Result<String> {
        // Beside the engine's weights, not at the root: `bm-tts` is VieNeu's
        let rel = engine_rel(engine);
        self.rsync_push(
            tts_binary,
            &format!("{rel}/bm-tts"),
            false,
            progress(live, "bm-tts"),
        )?;
        if let Some(runtime_dir) = runtime_dir {
            // Whatever the make target staged, rather than a version hardcoded here:
            let mut libs: Vec<std::path::PathBuf> = std::fs::read_dir(runtime_dir)
                .with_context(|| format!("reading the runtime dir {}", runtime_dir.display()))?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("libonnxruntime.so"))
                })
                .collect();
            libs.sort();
            if libs.is_empty() {
                anyhow::bail!(
                    "no libonnxruntime.so* in {}, run `make runtime` first",
                    runtime_dir.display()
                );
            }
            for lib in &libs {
                let name = lib.file_name().expect("filtered on a file name");
                let name = name.to_string_lossy();
                self.rsync_push(lib, &format!("{rel}/{name}"), false, progress(live, &name))?;
            }
        }

        // The SONAME has to be reachable *beside the binary* — the engine's
        let script = format!(
            r#"set -e
D="$HOME/{d}/{rel}"
cd "$D"
chmod +x bm-tts
LD_LIBRARY_PATH="$D" ./bm-tts --version >/dev/null 2>&1 || \
  {{ echo "bm-tts would not run, missing libonnxruntime.so.1 beside it?" >&2; exit 7; }}
echo "TTS-RUNTIME-OK ($(LD_LIBRARY_PATH="$D" ./bm-tts --version))"
"#,
            d = REMOTE_DIR,
            rel = rel,
        );
        let (code, stdout, stderr) = self.run(&script, 60)?;
        if code != 0 {
            anyhow::bail!(
                "installing the TTS runtime failed (exit {code}): {}",
                crate::util::head_chars(stderr.trim(), 300)
            );
        }
        Ok(stdout.trim().to_string())
    }
    /// Ask the box to take the artifact itself, and read the exit code as the
    fn fetch_models(
        &self,
        engine: &str,
        release: &crate::artifact::ModelsRelease,
        live: Option<&tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> std::result::Result<String, FetchOutcome> {
        if let Some(l) = live {
            let _ = l.send(format!(
                "[{}] models: fetching {} from the release (a CDN, not this machine's uplink)",
                self.target, release.tag
            ));
        }
        // Bounded well past the transfer: 363 MB on a 200 KB/s link is half an
        let (code, stdout, stderr) = self
            .run(&fetch_script(release, engine), 3600)
            .map_err(|e| FetchOutcome::Unreachable(e.to_string()))?;
        classify_fetch(code, &stdout, &stderr, &release.tag, "models")
    }
    /// Put the baked `models/` directory on the box: from the release when one
    pub fn install_models(
        &self,
        layout: &Layout,
        release: Option<&crate::artifact::ModelsRelease>,
        live: Option<&tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> Result<String> {
        let engine = layout.engine.as_str();
        let src = layout.models_dir();
        let src = &src;
        let rel = engine_rel(engine);
        if !src.is_dir() {
            anyhow::bail!(
                "no model files at {} — download the {engine} model in the app first",
                src.display()
            );
        }
        if let Some(r) = release {
            match self.fetch_models(engine, r, live) {
                Ok(line) => {
                    // The checksum list is the box's own statement about its
                    let sums = model_checksums(src);
                    if !sums.is_empty() {
                        self.write_model_checksums(engine, &sums)?;
                    }
                    // A release **is the bake**, and the bake has no voice
                    // store in it (see the manifest's DERIVED list): without
                    // this push a box that took its weights from the release
                    // has nothing at `models/voices.json`, and its sidecar
                    // exits at startup with `--voices does not exist`.
                    let store = baked_store_files(layout);
                    if !store.is_empty() {
                        self.rsync_push_files(&layout.root, &store)?;
                        return Ok(format!("{line} + voice store ({} file(s))", store.len()));
                    }
                    return Ok(line);
                }
                Err(FetchOutcome::Corrupt(e)) => {
                    // Not a fallback trigger. The bytes disagreed with the
                    anyhow::bail!(
                        "the release artifact does not verify and was not put in place: {e} \
                         (nothing was changed on this box; re-pack it on the preset-manager's \
                         Release page and re-publish, or clear `models_release` to push the directory)"
                    );
                }
                Err(FetchOutcome::Unreachable(e)) => {
                    if let Some(l) = live {
                        let _ = l.send(format!(
                            "[{}] release {} unreachable ({}), pushing models/ instead",
                            self.target, r.tag, e
                        ));
                    }
                }
            }
        }
        // `models.tar.zst` stays behind: it is the transfer artifact, and a box
        self.rsync_push_excluding(
            src,
            &format!("{rel}/models"),
            true,
            progress(live, "models"),
            MODELS_PUSH_EXCLUDES,
        )?;
        let sums = model_checksums(src);
        if !sums.is_empty() {
            self.write_model_checksums(engine, &sums)?;
        }
        // `sha256sum` is coreutils, so it is present on every platform these
        let script = format!(
            r#"D="$HOME/{d}/{rel}/models"
[ -f "$D/manifest.json" ] || {{ echo "models/manifest.json missing, incomplete bake" >&2; exit 8; }}
n=$(ls "$D" | wc -l)
L="$HOME/{d}/{rel}/models.sha256"
if ! command -v sha256sum >/dev/null 2>&1; then
  echo "MODELS-OK ($n files, NOT verified, sha256sum absent)" >&2
  exit 0
fi
if [ -f "$L" ]; then
  if ! out=$(cd "$D" && sha256sum -c "$L" 2>&1); then
    echo "$out" | grep -v ': OK$' | head -n 5 >&2
    echo "MODELS-CORRUPT, the weights here do not match the bake; nothing was rendered with them" >&2
    exit 10
  fi
  echo "MODELS-OK ($(wc -l < "$L") files verified)"
else
  echo "MODELS-OK ($n files, no checksum list)" >&2
fi
"#,
            d = REMOTE_DIR,
            rel = rel,
        );
        let (code, stdout, stderr) = self.run(&script, 600)?;
        if code != 0 {
            anyhow::bail!(
                "installing models failed (exit {code}): {}",
                crate::util::head_chars(stderr.trim(), 300)
            );
        }
        Ok(stdout.trim().to_string())
    }
    /// Write the `sha256sum -c` list the verify step reads.
    fn write_model_checksums(&self, engine: &str, sums: &[String]) -> Result<()> {
        let body = sums.join("\n");
        let script = format!(
            "cat > $HOME/{d}/{rel}/models.sha256 << 'EOF'\n{body}\nEOF\n",
            d = REMOTE_DIR,
            rel = engine_rel(engine),
        );
        let (code, _, stderr) = self.run(&script, 10)?;
        if code != 0 {
            anyhow::bail!("failed to write the model checksum list: {}", stderr.trim());
        }
        Ok(())
    }
    /// Best-effort opencode install for the digest lane. Auth stays manual
    pub fn ensure_opencode(&self, allow_install: bool) -> Result<String> {
        // `allow_install` is false on a box that already passed a full
        let (code, stdout, stderr) = self.run(&opencode_script(allow_install), 600)?;
        if code != 0 {
            anyhow::bail!("opencode check failed: {}", stderr.trim());
        }
        Ok(stdout.trim().to_string())
    }
    /// Best-effort zstd install: the sources bundle unpacks with it.
    pub fn ensure_zstd(&self) -> Result<String> {
        let (code, stdout, stderr) = self.run(&zstd_script(), 300)?;
        if code != 0 {
            return Ok(format!(
                "ZSTD-SKIP (check failed: {})",
                crate::util::head_chars(stderr.trim(), 120)
            ));
        }
        Ok(stdout.trim().to_string())
    }

    /// Best-effort ffmpeg install for the merge lane.
    pub fn ensure_ffmpeg(&self) -> Result<String> {
        let (code, stdout, stderr) = self.run(&ffmpeg_script(), 300)?;
        if code != 0 {
            // A failure to even run the check is itself a warning, never fatal:
            return Ok(format!(
                "FFMPEG-SKIP (check failed: {})",
                crate::util::head_chars(stderr.trim(), 120)
            ));
        }
        Ok(stdout.trim().to_string())
    }
    /// The merge stage's second engine, installed beside ffmpeg.
    pub fn ensure_sox(&self) -> Result<String> {
        let (code, stdout, stderr) = self.run(&sox_script(), 300)?;
        if code != 0 {
            return Ok(format!(
                "SOX-SKIP (check failed: {})",
                crate::util::head_chars(stderr.trim(), 120)
            ));
        }
        Ok(stdout.trim().to_string())
    }
    /// Start the TTS sidecar detached, unless it is already answering, and
    pub fn start_tts(&self, engine: &str) -> Result<String> {
        // The engine's tree holds the binary, its runtime and its weights; the
        let threads = match crate::config::tts_threads() {
            0 => String::new(),
            n => format!("--threads {n} "),
        };
        let dict = match crate::voices::dictionary(engine) {
            Some(name) => format!("--dict \"$E/models/{name}\" "),
            None => String::new(),
        };
        let script = format!(
            r#"D="$HOME/{d}"
E="$D/{rel}"
if [ "$(curl -s -o /dev/null -w '%{{http_code}}' --max-time 3 http://127.0.0.1:{port}/health)" = "200" ]; then
  echo "TTS-ALREADY-UP"; exit 0
fi
cd "$E" || exit 5
LD_LIBRARY_PATH="$E" nohup "$E/bm-tts" --models "$E/models" --codec "$E/models" \
  {dict}{threads}--voices "$E/models/voices.json" \
  --port {port} --bind 0.0.0.0 > "$D/tts.log" 2>&1 &
echo $! > "$D/tts.pid"
for _ in $(seq 1 120); do
  sleep 2
  [ "$(curl -s -o /dev/null -w '%{{http_code}}' --max-time 3 http://127.0.0.1:{port}/health)" = "200" ] && {{ echo "TTS-STARTED"; exit 0; }}
done
echo "TTS-STARTING (not ready after 240s, check $D/tts.log)"
"#,
            d = REMOTE_DIR,
            rel = engine_rel(engine),
            dict = dict,
            threads = threads,
            port = TTS_PORT
        );
        let (code, stdout, stderr) = self.run(&script, 300)?;
        if code != 0 {
            anyhow::bail!(
                "starting TTS failed (exit {code}): {}",
                crate::util::head_chars(stderr.trim(), 200)
            );
        }
        Ok(stdout.trim().to_string())
    }

    pub fn stop_tts(&self) -> Result<()> {
        let script = format!(
            // `pkill -x`, never `-f`: the pattern for a command-line match is
            r#"curl -s --max-time 2 -X POST http://127.0.0.1:{port}/shutdown >/dev/null 2>&1 || true
if [ -f "$HOME/{d}/tts.pid" ]; then kill "$(cat "$HOME/{d}/tts.pid")" 2>/dev/null || true; rm -f "$HOME/{d}/tts.pid"; fi
pkill -x bm-tts 2>/dev/null || true
echo stopped"#,
            d = REMOTE_DIR,
            port = TTS_PORT
        );
        let _ = self.run(&script, 30)?;
        Ok(())
    }

    /// Push one enrolled voice to this box and bounce only its TTS sidecar:
    /// the targeted form of the whole-models push `:prov` does. A box already
    /// speaking the voice is left alone; an unreachable one keeps the old
    /// path, and the next provision's hash check pushes everything.
    pub fn sync_voice(&self, layout: &Layout, name: &str) -> Result<Vec<String>> {
        let probe = self.probe(&layout.engine);
        if !probe.reachable {
            anyhow::bail!("{} unreachable, the next :prov covers it", self.target);
        }
        if probe
            .voices
            .iter()
            .any(|v| v == name || v.starts_with(&format!("{name} ")))
        {
            return Ok(vec![format!("{} already speaks {name}", self.target)]);
        }
        let files = baked_voice_files(layout, name);
        if files.is_empty() {
            return Ok(vec![format!(
                "{name} has nothing baked here yet, the next :prov covers {}",
                self.target
            )]);
        }
        let t0 = std::time::Instant::now();
        self.rsync_push_files(&layout.root, &files)?;
        let mut log = vec![format!(
            "{} <= {} ({}s)",
            self.target,
            files.join(", "),
            t0.elapsed().as_secs()
        )];
        // A current sidecar reloads the store itself, so a bounce is the
        // fallback, not the plan: re-probe, and restart only while the voice
        // is still missing from the roster it serves.
        if self
            .probe(&layout.engine)
            .voices
            .iter()
            .any(|v| v == name || v.starts_with(&format!("{name} ")))
        {
            log.push(format!("{} serves {name} with no restart", self.target));
            return Ok(log);
        }
        self.stop_tts()?;
        log.push(format!(
            "{} stopped TTS to reload the voice store",
            self.target
        ));
        log.push(format!(
            "{} tts: {}",
            self.target,
            self.start_tts(&layout.engine)?
        ));
        Ok(log)
    }

    /// Push only the small derived voice store to a box whose weights are
    /// already in sync or come from Hugging Face; the weight files on the box
    /// stay in place, or are fetched by the worker.
    pub fn install_voice_store(
        &self,
        layout: &Layout,
        live: Option<&tokio::sync::mpsc::UnboundedSender<String>>,
        hf_weights: bool,
    ) -> Result<String> {
        let store = baked_store_files(layout);
        if store.is_empty() {
            if hf_weights {
                let line = format!(
                    "[{}] no baked voice store at {} yet — the worker creates an empty one",
                    self.target,
                    layout.tts_voices().display()
                );
                if let Some(l) = live {
                    let _ = l.send(line.clone());
                }
                return Ok(line);
            }
            anyhow::bail!(
                "no baked voice store at {} — add a voice in the app first",
                layout.tts_voices().display()
            );
        }
        self.rsync_push_files(&layout.root, &store)?;
        let note = if hf_weights {
            "weights come from Hugging Face, not the push"
        } else {
            "weights already on the box"
        };
        if let Some(l) = live {
            let _ = l.send(format!(
                "[{}] voice store only ({} file(s)); {note}",
                self.target,
                store.len()
            ));
        }
        Ok(format!(
            "voice store ({} file(s)) pushed — {note}",
            store.len()
        ))
    }
}

/// The whole derived store, checkout-relative for `rsync_push_files`: the
/// store file plus every clip it names on a clip-store engine. A bake leaves
/// the store out on purpose, so this is what a release push has to add.
pub(crate) fn baked_store_files(layout: &Layout) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    // The store file itself travels even with no presets: the worker would
    // otherwise create an empty one, and a deleted store must be restored.
    if layout.tts_voices().is_file() {
        if let Ok(rel) = layout.tts_voices().strip_prefix(&layout.root) {
            files.push(rel.to_string_lossy().to_string());
        }
    }
    let names: Vec<String> = std::fs::read_to_string(layout.tts_voices())
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|doc| {
            doc.get("presets")
                .and_then(|p| p.as_object())
                .map(|p| p.keys().cloned().collect())
        })
        .unwrap_or_default();
    for name in names {
        for file in baked_voice_files(layout, &name) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    files
}

/// The baked files one voice owns, checkout-relative for `rsync_push_files`:
/// the shared store, plus its clip file on clip-store engines. Only files
/// actually on disk: a voice with nothing baked is `:prov`'s to push.
pub(crate) fn baked_voice_files(layout: &Layout, name: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut push = |abs: std::path::PathBuf| {
        if abs.is_file() {
            if let Some(rel) = abs
                .strip_prefix(&layout.root)
                .ok()
                .map(|r| r.to_string_lossy().to_string())
            {
                files.push(rel);
            }
        }
    };
    push(layout.tts_voices());
    if crate::voices::store_kind(&layout.engine) == crate::voices::VoiceStore::Clips {
        let file = std::fs::read_to_string(layout.tts_voices())
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|doc| {
                doc.get("presets")?
                    .get(name)?
                    .get("file")?
                    .as_str()
                    .map(str::to_string)
            });
        if let Some(file) = file {
            push(layout.models_dir().join(file));
        }
    }
    files
}
