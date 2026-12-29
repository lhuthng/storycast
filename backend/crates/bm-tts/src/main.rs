//! `bm-tts` — the pure-Rust TTS sidecar (VieNeu, Pocket, Chatterbox).

use anyhow::{Context, Result};
use bm_tts::server::{router, Backend, Server};
use bm_tts::synth::Synth;
use bm_tts::text::FrontEnd;
use bm_tts::voice::ReloadingRoster;
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "bm-tts",
    version,
    about = "Local TTS sidecar: VieNeu, Pocket and Chatterbox (ONNX, no Python)"
)]
struct Args {
    /// The backbone: config.json, tokenizer.json, vieneu_v3_heads.npz, the graphs.
    #[arg(long)]
    models: PathBuf,
    /// The MOSS audio codec's decode graph. VieNeu only: a bundle engine
    #[arg(long)]
    codec: Option<PathBuf>,
    /// The sea-g2p phoneme dictionary (`sea_g2p.bin`). VieNeu only: an engine
    #[arg(long)]
    dict: Option<PathBuf>,
    /// The preset voice store (`voices_v3_turbo.json`).
    #[arg(long)]
    voices: PathBuf,
    /// The declared-sound judge's directory: its ONNX graph and `tokenizer/`.
    /// Absent is the normal case — the box then answers no verdicts.
    #[arg(long)]
    judge: Option<PathBuf>,
    #[arg(long, default_value_t = 8818)]
    port: u16,
    #[arg(long, default_value = "0.0.0.0")]
    bind: String,
    /// ONNX intra-op threads. 0 = half the cores, capped at 8, like the reference.
    #[arg(long, default_value_t = 0)]
    threads: usize,
}

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("building the tokio runtime")?;
    runtime.block_on(serve())
}

async fn serve() -> Result<()> {
    let args = Args::parse();

    for (what, p) in [("models", &args.models), ("voices", &args.voices)] {
        if !p.exists() {
            anyhow::bail!("--{what} does not exist: {}", p.display());
        }
    }

    let addr = format!("{}:{}", args.bind, args.port);
    // **Bind first.** The port is the single-instance lock, and taking it before
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    let server = Server::new();
    // Exit immediately if the spawning parent dies and closes its stdin pipe.
    if std::env::var_os("BM_TTS_EXIT_ON_STDIN_EOF").is_some_and(|v| v == "1") {
        let srv = server.clone();
        let _ = std::thread::Builder::new()
            .name("bm-tts-parent-watch".into())
            .spawn(move || {
                use std::io::Read;
                let mut stdin = std::io::stdin().lock();
                let mut buf = [0u8; 64];
                while let Ok(n) = stdin.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                }
                eprintln!("parent closed stdin — exiting");
                srv.request_shutdown();
                std::thread::sleep(std::time::Duration::from_secs(2));
                std::process::exit(0);
            });
    }
    let serving = tokio::spawn({
        let router = router(server.clone());
        async move { axum::serve(listener, router).await }
    });
    eprintln!("TTS worker on {addr} bound — loading models (health answers 503 until ready)");

    // The load is blocking CPU/IO: keep it off the async threads so the bound
    let started = std::time::Instant::now();
    let (models, codec, dict, voices_path) = (
        args.models.clone(),
        args.codec.clone(),
        args.dict.clone(),
        args.voices.clone(),
    );
    let _ = &codec;
    let threads = args.threads;
    let is_pocket = models.join("pocket.safetensors").is_file();
    let is_chatterbox = chatterbox_tree(&models);
    let (backend, voices, default) = tokio::task::spawn_blocking(move || -> Result<_, _> {
        // A Pocket tree handed to a VieNeu-only build is refused rather than
        #[cfg(not(feature = "pocket"))]
        if is_pocket {
            anyhow::bail!(
                "{} is a Pocket TTS tree, but this bm-tts was built without it — \
                 rebuild with `--features pocket`",
                models.display()
            );
        }

        // The `return` (rather than if/else) is load-bearing: without the
        #[cfg(feature = "pocket")]
        if is_pocket {
            let engine = bm_tts::pocket::Pocket::load(&models, &voices_path, threads)?;
            let voices = engine.voices.len();
            let default = engine.default_voice.clone().unwrap_or_else(|| "?".into());
            return Ok((
                Backend::Pocket {
                    engine: Box::new(engine),
                },
                voices,
                default,
            ));
        }

        if is_chatterbox {
            let engine = bm_tts::chatterbox::Chatterbox::load(&models, &voices_path, threads)?;
            let voices = engine.voices.len();
            let default = engine.default_voice.clone().unwrap_or_else(|| "?".into());
            return Ok((
                Backend::Chatterbox {
                    engine: Box::new(engine),
                },
                voices,
                default,
            ));
        }

        {
            let (codec, dict) = match (codec, dict) {
                (Some(c), Some(d)) => (c, d),
                (None, _) => anyhow::bail!("--codec is required for the vieneu engine"),
                (_, None) => anyhow::bail!("--dict is required for the vieneu engine"),
            };
            // The codec is a *directory* holding the decode graph, not a file:
            if !codec.is_dir() {
                anyhow::bail!(
                    "--codec does not exist or is not a directory: {}",
                    codec.display()
                );
            }
            if !dict.is_file() {
                anyhow::bail!("--dict does not exist: {}", dict.display());
            }
            let front = FrontEnd::new(dict.to_str().context("--dict must be valid UTF-8")?)?;
            let roster = ReloadingRoster::load(&voices_path)?;
            let synth = Synth::load(&models, &codec, threads)?;
            let voices = roster.with(|r| Ok(r.voices.len()))?;
            let default = roster
                .with(|r| Ok(r.default_voice.clone()))?
                .unwrap_or_else(|| "?".into());
            Ok((
                Backend::Vieneu {
                    front,
                    roster,
                    synth,
                },
                voices,
                default,
            ))
        }
    })
    .await
    .context("the model-load task panicked")??;

    let judge = match args.judge.as_deref() {
        Some(dir) => match bm_tts::judge::Judge::from_dir(dir) {
            Ok(j) => j,
            // A judge that will not load must not take the renderer with it.
            Err(e) => {
                eprintln!("judge: not loaded ({e:#}) — this box answers no verdicts");
                None
            }
        },
        None => None,
    };
    let judging = judge.is_some();
    server.fill(backend, judge);
    eprintln!(
        "loaded {voices} preset voices (default {default:?}) in {:.1?} — now serving on {addr}{}",
        started.elapsed(),
        if judging { ", judge loaded" } else { "" }
    );

    // Two ways to end: the serve task failing, or a `POST /shutdown`. Returning
    tokio::select! {
        r = serving => {
            r.context("the serve task panicked")?.context("serving")?;
        }
        _ = server.await_shutdown() => {
            eprintln!("shutdown requested — exiting (the model returns to the OS)");
        }
    }
    Ok(())
}

/// Whether the models directory carries a Chatterbox ONNX tree.
fn chatterbox_tree(models: &std::path::Path) -> bool {
    [
        "speech_encoder.onnx",
        "embed_tokens.onnx",
        "language_model_q4.onnx",
        "conditional_decoder.onnx",
    ]
    .into_iter()
    .any(|name| models.join(name).is_file())
}
