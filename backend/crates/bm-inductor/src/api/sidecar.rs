use super::*;

/// Build the client used for every TTS-sidecar call.
pub(crate) fn sidecar_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Health plus capability, mirroring the agent's sidecar gate: the server
pub(crate) async fn sidecar_serving(base: &str) -> bool {
    let Ok(http) = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .no_proxy()
        .build()
    else {
        return false;
    };
    let health = http
        .get(format!("{base}/health"))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);
    if !health {
        return false;
    }
    let Ok(resp) = http.get(format!("{base}/policy")).send().await else {
        return false;
    };
    let text = resp.text().await.unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|p| p.get("allowed_voices").cloned())
        .and_then(|v| v.as_array().cloned())
        .is_some()
}

/// Start the local sidecar for audition duty unless one already answers.
pub(crate) async fn ensure_sidecar(layout: &bm_core::Layout) -> anyhow::Result<()> {
    if let Some(missing) = layout.missing_tts_model_file() {
        anyhow::bail!(
            "{} TTS model is not installed at {} (missing {missing}) — download it in the app (set :release when empty)",
            layout.engine,
            layout.models_dir().display()
        );
    }
    if sidecar_serving(SIDECAR).await {
        return Ok(());
    }
    let port = SIDECAR
        .rsplit(':')
        .next()
        .and_then(|p| p.trim_end_matches('/').parse().ok())
        .unwrap_or(8818);
    let (bin, args) = layout.sidecar_command(port, bm_core::config::tts_threads());
    if !bin.is_file() {
        anyhow::bail!(
            "no TTS sidecar at {} — build it (`make build`) or provision this box",
            bin.display()
        );
    }
    // Detached by dropping the handle: this is audition duty, not a render
    let _ = tokio::process::Command::new(&bin)
        .args(&args)
        .env("LD_LIBRARY_PATH", layout.tts_lib_dir())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if sidecar_serving(SIDECAR).await {
            return Ok(());
        }
    }
    anyhow::bail!("TTS sidecar started but never answered /health")
}

/// Render one voice's speech so it can be auditioned before it is assigned.
pub(crate) async fn op_preview_voice(
    layout: &bm_core::Layout,
    voice: &str,
    text: Option<&str>,
) -> OpResult {
    let voice = voice.trim();
    if voice.is_empty() {
        return OpResult::fail("preview needs a voice name");
    }
    let model = layout.host_model_status();
    if model.blocked() {
        let why = if model.state == bm_proto::ModelState::Missing {
            format!(
                "{} TTS model is not installed at {} (missing {}) — download it in the app (set :release when empty)",
                layout.engine,
                layout.models_dir().display(),
                model.missing.as_deref().unwrap_or("models/manifest.json")
            )
        } else {
            model.headline()
        };
        return OpResult::fail_model(format!("preview {voice}: {why}"), model);
    }
    // Audition is the one path that needs TTS with no render task running:
    if let Err(e) = ensure_sidecar(layout).await {
        return OpResult::fail(format!("preview {voice}: {e:#}"));
    }
    // Two routes into the sidecar, and the difference is the point. No text
    let line = text.map(str::trim).filter(|t| !t.is_empty());
    let (path, body) = match line {
        Some(t) => ("/infer", serde_json::json!({"voice": voice, "text": t})),
        None => ("/preview", serde_json::json!({"voice": voice})),
    };
    let http = match reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .no_proxy()
        .build()
    {
        Ok(c) => c,
        Err(e) => return OpResult::fail(format!("preview {voice}: {e:#}")),
    };
    // A voice enrolled while the sidecar was running sits on disk and unknown
    // in its memory, so one refused preview reloads and asks again. Once: a
    // second refusal is the sidecar's own answer to give.
    let mut reloaded = false;
    let resp = loop {
        let resp = match http
            .post(format!("{SIDECAR}{path}"))
            .json(&body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return OpResult::fail(format!(
                    "preview {voice}: TTS sidecar unreachable at {SIDECAR} ({e})"
                ))
            }
        };
        if resp.status().is_success() {
            break resp;
        }
        let code = resp.status().as_u16();
        let msg = resp.text().await.unwrap_or_default();
        if !reloaded && reload_for(layout, voice, &msg).await {
            reloaded = true;
            continue;
        }
        return OpResult::fail(preview_refusal(layout, voice, code, &msg));
    };
    let bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => return OpResult::fail(format!("preview {voice}: read failed ({e})")),
    };
    let what = match line {
        Some(_) => "line",
        None => "sample",
    };
    audio_result(voice, what, &bytes)
}

/// Whether this machine's voice store holds `voice`. True means the sidecar's
/// own bytes are wrong, not that the voice is missing.
pub(crate) fn on_disk(layout: &bm_core::Layout, voice: &str) -> bool {
    let want = folded(voice);
    bm_core::pool::installed_voices(layout)
        .is_some_and(|names| names.iter().any(|n| n == voice || folded(n) == want))
}

/// The same key the sidecar looks up by (`bm_tts::voice::norm`): folded with
/// separators dropped, so `phong-le-2` still finds `Phong Le 2`.
fn folded(s: &str) -> String {
    bm_core::util::fold(s)
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .collect()
}

/// Bake the voice into the store the sidecar loads, recycle it, and say whether
/// the caller should retry. False when the voice is missing everywhere: a
/// reload would not change the answer. The sidecar loads its roster once at
/// startup, and `:prov` cannot help — it pushes to workers, not to this box.
async fn reload_for(layout: &bm_core::Layout, voice: &str, body: &str) -> bool {
    if !body.contains("unknown voice") || !layout.tts_voices().is_file() {
        return false;
    }
    // A preset enrolled here lives in the python venv store until a bake moves
    // it into `models/voices.json`, which is the file the sidecar reads.
    bm_core::pool::bake_missing_voices(layout);
    if !on_disk(layout, voice) {
        return false;
    }
    recycle_sidecar().await;
    // A sidecar that never came back reads as unreachable on the retry, which
    // is what the operator needs to see anyway.
    let _ = ensure_sidecar(layout).await;
    true
}

/// Ask the local sidecar to exit so the next call loads the store on disk.
/// The agent recycles the model it guards the same way (`POST /shutdown`).
async fn recycle_sidecar() {
    let http = sidecar_client(Duration::from_secs(10));
    let _ = http.post(format!("{SIDECAR}/shutdown")).send().await;
    // Its port is the single-instance lock: wait it out, or the replacement
    // loses the bind and this preview fails on a dying process.
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let up = http
            .get(format!("{SIDECAR}/health"))
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false);
        if !up {
            return;
        }
    }
}

/// Why the sidecar refused a preview, in the operator's terms. `unknown voice`
/// is the one refusal its own message gets wrong: it advises `:prov`, which
/// enrolls nothing on the machine that just said no.
pub(crate) fn preview_refusal(
    layout: &bm_core::Layout,
    voice: &str,
    code: u16,
    body: &str,
) -> String {
    if body.contains("unknown voice") {
        return if on_disk(layout, voice) {
            format!(
                "preview {voice}: the sidecar reloaded and still does not know it — enroll it into {} (`:N`/`:A`), then preview again",
                layout.tts_voices().display()
            )
        } else {
            format!(
                "preview {voice}: not enrolled on this machine — `:N`/`:A` enrolls a clip from this book's refs/, then `:prov` pushes it to the workers"
            )
        };
    }
    format!(
        "preview {voice}: sidecar {code} — {}",
        bm_core::util::head_chars(body.trim(), 200)
    )
}

/// Turn a rendered wav into the op's answer.
pub(crate) fn audio_result(voice: &str, what: &str, bytes: &[u8]) -> OpResult {
    if bytes.is_empty() {
        // A 200 with an empty body is not audio. Passing it on would make the
        return OpResult::fail(format!("preview {voice}: the sidecar returned no audio"));
    }
    OpResult::ok(format!(
        "preview {voice} ({what}): {} KB",
        bytes.len() / 1024
    ))
    .with_audio_b64(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        bytes,
    ))
}

/// Serve a rendered segment for a voice, or synthesize when none fits.
pub(crate) async fn op_segment(
    layout: &bm_core::Layout,
    engine: &str,
    character: &str,
    voice: &str,
    text: Option<&str>,
    skip: Option<&str>,
) -> OpResult {
    let voice = voice.trim();
    if voice.is_empty() {
        return OpResult::fail("segment needs a voice name");
    }
    let synced = layout.clone();
    let _ = tokio::task::spawn_blocking(move || synced.sync_holding()).await;
    let note = cache_note(layout);
    let cands = bm_core::assemble::rendered_segments(layout, engine, voice);
    // An exact line is either served from cache or synthesized as-is.
    if let Some(want) = text.map(str::trim).filter(|t| !t.is_empty()) {
        if let Some(pick) = bm_core::assemble::pick_exact(&cands, character, want) {
            return serve_segment(pick, note);
        }
        return synth_line(layout, voice, character, want, note).await;
    }
    let skip = skip.map(str::trim).filter(|s| !s.is_empty());
    if let Some(pick) = bm_core::assemble::pick_rendered_excluding(&cands, character, skip) {
        return serve_segment(pick, note);
    }
    if let Some(line) = bm_core::assemble::script_line_for(layout, character, skip) {
        return synth_line(layout, voice, character, &line, note).await;
    }
    let mut msg = bm_core::assemble::segment_miss(layout, character, voice, false);
    msg.push_str(note);
    OpResult::fail(msg)
}

async fn synth_line(
    layout: &bm_core::Layout,
    voice: &str,
    character: &str,
    line: &str,
    note: &str,
) -> OpResult {
    let mut res = op_preview_voice(layout, voice, Some(line)).await;
    if res.ok {
        res.line_speaker = (!character.trim().is_empty()).then(|| character.to_string());
        res.line_text = Some(line.to_string());
        res.message = format!(
            "“{}” was not rendered yet — synthesized for ear proof ({}){}",
            bm_core::util::head_chars(line, 40),
            res.message,
            note
        );
    }
    res
}

fn cache_note(layout: &bm_core::Layout) -> &'static str {
    if !layout.audio_is_holding() {
        return "";
    }
    if layout.audio_offline() {
        " — the cache folder is away; using the workspace holding folder"
    } else {
        " — the cache is back, but not all held takes copied in; they stay in the workspace holding folder"
    }
}

/// Turn a picked segment into the op's answer: bytes, plus whose sentence it
fn serve_segment(pick: &bm_core::assemble::RenderedSegment, note: &str) -> OpResult {
    let bytes = match pick.read_bytes() {
        Ok(b) => b,
        Err(e) => return OpResult::fail(format!("segment unreadable: {e}")),
    };
    let mut res = OpResult::ok(format!(
        "segment: “{}” ch{} ({} KB, rendered — nothing synthesized){}",
        pick.speaker,
        pick.chapter,
        bytes.len() / 1024,
        note
    ))
    .with_audio_b64(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        &bytes,
    ));
    if !pick.text.trim().is_empty() {
        res = res.with_line(pick.speaker.clone(), pick.text.clone());
    }
    res
}
