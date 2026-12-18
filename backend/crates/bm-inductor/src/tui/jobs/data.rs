use super::reqs::send;
use super::reqs::DoneKind;
use super::reqs::Ev;
use super::*;

pub(crate) async fn job_op(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    api: String,
    http: reqwest::Client,
    req: OpRequest,
    layout: bm_core::Layout,
) {
    // Ops can wait on the analyzer for minutes; the shared 15s
    // budget would abandon a legitimately slow one. A whole book's push is
    // slower still: it sends every chapter the server does not have yet.
    let secs = if req.op == Op::Upload { 3600 } else { 300 };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(secs))
        .build()
        .unwrap_or(http);
    let name = req.op.as_str().to_string();
    let voice = req.voice.clone();
    let op = req.op;
    let key = op_key(&req);
    let character = req.character.clone();
    let mut audio_b64: Option<String> = None;
    let mut line_speaker: Option<String> = None;
    let mut line_text: Option<String> = None;
    let ok = match http.post(format!("{api}/api/op")).json(&req).send().await {
        Ok(r) => match r.json::<bm_proto::OpResult>().await {
            Ok(res) => {
                let level = if res.ok { Level::Ok } else { Level::Error };
                send(&tx, level, format!("{name}: {}", res.message));
                audio_b64 = res.audio_b64;
                line_speaker = res.line_speaker;
                line_text = res.line_text;
                res.ok
            }
            Err(e) => {
                send(&tx, Level::Error, format!("{name}: bad result: {e}"));
                false
            }
        },
        Err(e) => {
            // Swap-voice and remix survive a dead inductor: same mutation
            if op == Op::SwapVoice {
                match crate::api::offline_swap(
                    &api,
                    &layout,
                    &character.clone().unwrap_or_default(),
                    &voice.clone().unwrap_or_default(),
                )
                .await
                {
                    Ok(msg) => {
                        send(&tx, Level::Ok, format!("{name}: {msg}"));
                        true
                    }
                    Err(msg) => {
                        send(
                            &tx,
                            Level::Error,
                            format!("{name}: {msg} (inductor also unreachable: {e})"),
                        );
                        false
                    }
                }
            } else if op == Op::Remix {
                match crate::api::offline_remix(
                    &api,
                    &layout,
                    req.speed,
                    req.effect_volume,
                    req.music_volume,
                    req.inject_volume,
                )
                .await
                {
                    Ok(msg) => {
                        send(&tx, Level::Ok, format!("{name}: {msg}"));
                        true
                    }
                    Err(msg) => {
                        send(
                            &tx,
                            Level::Error,
                            format!("{name}: {msg} (inductor also unreachable: {e})"),
                        );
                        false
                    }
                }
            } else if op == Op::SoundChanged {
                match crate::api::offline_sound_changed(&api, &layout).await {
                    Ok(msg) => {
                        send(&tx, Level::Ok, format!("{name}: {msg}"));
                        true
                    }
                    Err(msg) => {
                        send(
                            &tx,
                            Level::Error,
                            format!("{name}: {msg} (inductor also unreachable: {e})"),
                        );
                        false
                    }
                }
            } else {
                send(&tx, Level::Error, format!("{name} failed: {e}"));
                false
            }
        }
    };
    let _ = tx.send(Ev::Done(DoneKind::Op {
        op,
        key,
        ok,
        voice,
        audio_b64,
        line_speaker,
        line_text,
    }));
}

/// One `/api/state` read on its own task, for the `r` key.
pub(crate) async fn job_refresh_state(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    api: String,
    http: reqwest::Client,
) {
    let _ = tx.send(Ev::PollStart);
    let _ = tx.send(Ev::State(fetch_state(&http, &api).await));
    // Every arm of `run_job` owes exactly one of these; see `job_load_lines`.
    let _ = tx.send(Ev::Done(DoneKind::Other));
}

pub(crate) async fn job_load_roster(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    api: String,
    http: reqwest::Client,
    layout: bm_core::Layout,
) {
    // Instant first: every piece the picker needs is on this disk, so show
    let disk = layout.clone();
    match tokio::task::spawn_blocking(move || crate::api::local_roster(&disk)).await {
        Ok(roster) => {
            let _ = tx.send(Ev::Roster(Ok(roster)));
        }
        Err(e) => {
            let _ = tx.send(Ev::Roster(Err(format!("local roster failed: {e}"))));
        }
    }
    // ...then upgrade to live when the inductor answers with a sidecar
    if let Ok(r) = http.get(format!("{api}/api/roster")).send().await {
        if let Ok(roster) = r.json::<Roster>().await {
            if roster.source.starts_with("live") {
                let _ = tx.send(Ev::Roster(Ok(roster)));
            }
        }
    }
    let _ = tx.send(Ev::Done(DoneKind::Other));
}

/// Index every script's lines by speaker, off the UI thread.
pub(crate) async fn job_load_lines(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    layout: bm_core::Layout,
) {
    let res = tokio::task::spawn_blocking(move || crate::tui::audition::index_lines(&layout))
        .await
        .unwrap_or_else(|e| Err(format!("line index task failed: {e}")));
    let _ = tx.send(Ev::Lines(res));
    // `dispatch` counts every job and only `Done` decrements, so a job that
    let _ = tx.send(Ev::Done(DoneKind::Other));
}

/// Read the sound-design pools and what each entry is used for, off the UI
pub(crate) async fn job_load_sounds(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    layout: bm_core::Layout,
) {
    let res = tokio::task::spawn_blocking(move || crate::tui::sound::load(&layout))
        .await
        .unwrap_or_else(|e| Err(format!("sound design task failed: {e}")));
    let _ = tx.send(Ev::Sounds(res.map(Box::new)));
    // Every arm of `run_job` owes exactly one of these; see `job_load_lines`.
    let _ = tx.send(Ev::Done(DoneKind::Other));
}

/// Serve a rendered segment without an inductor, or synthesize one locally.
pub(crate) async fn job_segment(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    layout: bm_core::Layout,
    character: String,
    voice: String,
    text: String,
    skip: String,
) {
    let key = op_key(&OpRequest {
        op: Op::Segment,
        ..Default::default()
    });
    let voice_job = voice.clone();
    let cache = layout.clone();
    let engine = crate::settings_for(&layout).engine;
    let out = tokio::task::spawn_blocking(move || {
        layout.sync_holding();
        let cands = bm_core::assemble::rendered_segments(&layout, &engine, &voice_job);
        // Exact line first: serve its take, or render that same line now.
        let want = text.trim();
        if !want.is_empty() {
            if let Some(pick) = bm_core::assemble::pick_exact(&cands, &character, want) {
                return serve_local_segment(pick).map(|(s, t, b, n)| (s, t, b, n, false));
            }
            let made = (|| -> Result<(String, String, String, usize, bool), String> {
                let bytes = super::local_tts::synth(&layout, &voice_job, want)?;
                Ok((
                    character.clone(),
                    want.to_string(),
                    B64.encode(&bytes),
                    bytes.len(),
                    true,
                ))
            })();
            return made;
        }
        let skip = Some(skip.trim()).filter(|s| !s.is_empty());
        if let Some(pick) = bm_core::assemble::pick_rendered_excluding(&cands, &character, skip) {
            return serve_local_segment(pick).map(|(s, t, b, n)| (s, t, b, n, false));
        }
        if let Some(line) = bm_core::assemble::script_line_for(&layout, &character, skip) {
            let bytes = super::local_tts::synth(&layout, &voice_job, &line)?;
            return Ok((
                character.clone(),
                line,
                B64.encode(&bytes),
                bytes.len(),
                true,
            ));
        }
        let mut msg = bm_core::assemble::segment_miss(&layout, &character, &voice_job, false);
        msg.push_str("; connect (:B) to synthesize instead");
        Err(msg)
    })
    .await;
    let note = if cache.audio_is_holding() {
        if cache.audio_offline() {
            "; cache folder away — using workspace holding"
        } else {
            "; cache is back — held takes still wait in workspace holding"
        }
    } else {
        ""
    };
    match out {
        Ok(Ok((speaker, text, b64, len, synthesized))) => {
            let how = if synthesized {
                "local — synthesized for ear proof"
            } else {
                "local — nothing synthesized"
            };
            send(
                &tx,
                Level::Ok,
                format!("segment: “{speaker}” ({} KB, {how}{note})", len / 1024),
            );
            let (line_speaker, line_text) = if text.trim().is_empty() {
                (None, None)
            } else {
                (Some(speaker), Some(text))
            };
            let _ = tx.send(Ev::Done(DoneKind::Op {
                op: Op::Segment,
                key,
                ok: true,
                voice: Some(voice),
                audio_b64: Some(b64),
                line_speaker,
                line_text,
            }));
        }
        Ok(Err(msg)) => fail_segment(&tx, &key, &voice, msg),
        Err(e) => fail_segment(&tx, &key, &voice, format!("segment task crashed: {e}")),
    }
}

/// A picked local segment into the job's answer shape: speaker, text, base64
fn serve_local_segment(
    pick: &bm_core::assemble::RenderedSegment,
) -> Result<(String, String, String, usize), String> {
    let bytes = pick.read_bytes()?;
    Ok((
        pick.speaker.clone(),
        pick.text.clone(),
        B64.encode(&bytes),
        bytes.len(),
    ))
}

/// Synthesize one line with this checkout's pure-Rust sidecar: the disconnected form of
pub(crate) async fn job_preview_local(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    layout: bm_core::Layout,
    voice: String,
    text: String,
) {
    let key = op_key(&OpRequest {
        op: Op::PreviewVoice,
        ..Default::default()
    });
    let voice_done = voice.clone();
    let done = |ok: bool, audio_b64: Option<String>| {
        Ev::Done(DoneKind::Op {
            op: Op::PreviewVoice,
            key: key.clone(),
            ok,
            voice: Some(voice_done.clone()),
            audio_b64,
            line_speaker: None,
            line_text: None,
        })
    };
    let out =
        tokio::task::spawn_blocking(move || super::local_tts::synth(&layout, &voice, &text)).await;
    match out {
        Ok(Ok(bytes)) if !bytes.is_empty() => {
            send(
                &tx,
                Level::Ok,
                format!("preview {voice_done} (local): {} KB", bytes.len() / 1024),
            );
            let _ = tx.send(done(true, Some(B64.encode(&bytes))));
        }
        Ok(Ok(_)) => {
            send(
                &tx,
                Level::Error,
                format!("preview {voice_done} (local): no audio rendered"),
            );
            let _ = tx.send(done(false, None));
        }
        Ok(Err(e)) => {
            send(
                &tx,
                Level::Error,
                format!("preview {voice_done} (local): {e}"),
            );
            let _ = tx.send(done(false, None));
        }
        Err(e) => {
            send(
                &tx,
                Level::Error,
                format!("preview {voice_done} (local) task failed: {e}"),
            );
            let _ = tx.send(done(false, None));
        }
    }
}

fn fail_segment(tx: &tokio::sync::mpsc::UnboundedSender<Ev>, key: &str, voice: &str, msg: String) {
    send(tx, Level::Error, format!("segment failed: {msg}"));
    let _ = tx.send(Ev::Done(DoneKind::Op {
        op: Op::Segment,
        key: key.to_string(),
        ok: false,
        voice: Some(voice.to_string()),
        audio_b64: None,
        line_speaker: None,
        line_text: None,
    }));
}

/// Fetch the local engine's model bundle from the configured release, then
/// recreate its derived voice store. Runs off the UI thread: hundreds of MB.
pub(crate) async fn job_download_models(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    layout: bm_core::Layout,
) {
    let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
        if !bm_core::pool::can_restore_voice_store(&layout) {
            return Err(format!(
                "cannot restore the voice store after download — no voices.json here and no local Python/refs source; set up this machine first ({})",
                layout.tts_voices().display()
            ));
        }
        let repo = bm_core::config::Settings::load(&layout.settings()).models_release;
        let source = bm_core::voices::hf_source(&layout.engine);
        let mut release_error: Option<String> = None;
        // Chatterbox carries workspace reference clips beside its weights;
        // land the pinned HF files in place so the refs directory survives.
        let prefer_hf = bm_core::voices::prefers_hf_source(&layout.engine) && source.is_some();
        if !repo.trim().is_empty() && !prefer_hf {
            match bm_core::artifact::download_models(
                &layout.models_dir(),
                repo.trim(),
                &layout.engine,
                |_, _| {},
            ) {
                Ok(landing) => {
                    let seeded = bm_core::pool::ensure_voice_store(&layout);
                    if let Some(missing) = layout.missing_tts_model_file() {
                        return Err(format!(
                            "model downloaded but still incomplete at {} (missing {missing})",
                            layout.models_dir().display()
                        ));
                    }
                    let extra = if seeded.is_empty() {
                        String::new()
                    } else {
                        format!("; enrolled {}", seeded.join(", "))
                    };
                    return Ok(format!(
                        "{} TTS model downloaded ({} — {} MiB){extra}",
                        layout.engine,
                        landing.tag,
                        landing.bytes / (1024 * 1024)
                    ));
                }
                Err(e) if source.is_none() => return Err(format!("{e:#}")),
                Err(e) => release_error = Some(format!("{e:#}")),
            }
        }
        let Some(src) = source else {
            return Err(release_error
                .unwrap_or_else(|| "no models release configured — set `:release <bucket URL or owner/name>` first".into()));
        };
        let token = bm_core::model::hf_token();
        if src.gated && token.is_none() {
            return Err(
                "Hugging Face login needed — set HF_TOKEN or run `hf auth login` on this host"
                    .into(),
            );
        }
        let _status = bm_core::model::download_hf_model(&layout, token.as_deref(), |_, _, _| {})
            .map_err(|e| e.to_string())?;
        let total: u64 = src.files.iter().map(|f| f.bytes).sum();
        let seeded = bm_core::pool::ensure_voice_store(&layout);
        if let Some(missing) = layout.missing_tts_model_file() {
            return Err(format!(
                "model downloaded but still incomplete at {} (missing {missing})",
                layout.models_dir().display()
            ));
        }
        let extra = if seeded.is_empty() {
            String::new()
        } else {
            format!("; enrolled {}", seeded.join(", "))
        };
        let fallback = release_error
            .map(|e| format!("release download failed ({e}); "))
            .unwrap_or_default();
        Ok(format!(
            "{fallback}{} TTS model downloaded from Hugging Face {} ({} MiB){extra}",
            layout.engine,
            src.repo,
            total / (1024 * 1024)
        ))
    })
    .await;
    match res {
        Ok(Ok(msg)) => {
            send(&tx, Level::Ok, msg.clone());
            let _ = tx.send(Ev::ModelsDownloaded(Ok(msg)));
        }
        Ok(Err(e)) => {
            send(&tx, Level::Error, format!("model download failed: {e}"));
            let _ = tx.send(Ev::ModelsDownloaded(Err(e)));
        }
        Err(e) => {
            let e = format!("model download task failed: {e}");
            send(&tx, Level::Error, e.clone());
            let _ = tx.send(Ev::ModelsDownloaded(Err(e)));
        }
    }
    let _ = tx.send(Ev::Done(DoneKind::Other));
}
pub(crate) async fn job_llm_models(
    tx: tokio::sync::mpsc::UnboundedSender<Ev>,
    provider: String,
    kind: String,
    base_url: String,
    key: String,
) {
    let result = bm_core::digest::fetch_models(&provider, &kind, &base_url, &key)
        .await
        .map_err(|e| format!("{provider}: {e:#}"));
    let _ = tx.send(Ev::LlmModels { provider, result });
}

#[cfg(test)]
mod tests {
    use super::super::provision::provision_stop_reason;

    #[test]
    fn a_provision_stop_names_the_cause_the_run_carried() {
        // The pre-flight failure that started all this: the log line is right
        let why = "no TTS sidecar binary for linux/x86_64 at /repo/backend/target/x86_64-unknown-linux-gnu/release/bm-tts (linux/x86_64: `make tts`)";
        let lines = vec![
            "[10.0.0.1] profile: xianxia (6b8d5fc00761)".to_string(),
            format!("[10.0.0.1] {why}"),
        ];
        assert_eq!(provision_stop_reason(Some(why), &lines), why);
        // The scan alone still cannot see it, the honest reason the field
        assert_eq!(provision_stop_reason(None, &lines), "provision INCOMPLETE");
    }

    #[test]
    fn a_carried_reason_is_used_verbatim_and_keeps_its_own_words() {
        let why = "no local profile loaded — load one first (`:profile` in the dashboard)";
        assert_eq!(
            provision_stop_reason(Some(why), &["[10.0.0.1] unrelated".to_string()]),
            why
        );
    }

    #[test]
    fn the_log_scan_still_finds_the_inner_cause_and_drops_the_address() {
        let lines = vec![
            "[10.0.0.1] agent install failed: rsync push failed".to_string(),
            "[10.0.0.1] rsync: command not found".to_string(),
        ];
        assert_eq!(
            provision_stop_reason(None, &lines),
            "rsync: command not found",
            "the root cause, not the wrapper, and without the address the pane already shows"
        );
    }

    #[test]
    fn a_failure_with_nothing_to_say_says_only_that_it_is_incomplete() {
        // The last resort, and the string this whole change exists to avoid.
        let lines = vec!["[10.0.0.1] starting worker".to_string()];
        assert_eq!(provision_stop_reason(None, &lines), "provision INCOMPLETE");
        // An empty carried reason is not a reason.
        assert_eq!(
            provision_stop_reason(Some("   "), &lines),
            "provision INCOMPLETE"
        );
    }
}
