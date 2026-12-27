//! `bm ctl` HTTP client talking to a running workspace Conductor over `.conductor.lock`.

use anyhow::{Context, Result};
use clap::Subcommand;
use serde_json::{json, Value};

#[derive(Subcommand)]
pub(crate) enum CtlCmd {
    /// Print Conductor health and connected workers.
    Status,
    /// Start or resume the pipeline run.
    Run,
    /// Pause scheduling new jobs (let in-flight finish).
    Pause,
    /// Cancel in-flight jobs and return to idle.
    Stop,
    /// Gracefully shut down the Conductor (and optionally its workers).
    Shutdown {
        #[arg(long)]
        workers: bool,
    },
    /// List live workers.
    Workers,
    /// Spawn a local worker connected to this Conductor.
    SpawnLocal,
    /// Re-link a standby/disconnected worker into the fleet.
    Connect { id: String },
    /// Unlink a worker into standby (stays alive, takes no jobs).
    Disconnect { id: String },
    /// Shut down a worker process cleanly.
    ShutdownWorker { id: String },
    /// Toggle drain on a worker.
    Drain { id: String },
    /// Ask a worker to re-probe its capabilities.
    Recheck { id: String },
    /// Ask a worker to install an engine's runtime and weights.
    InstallEngine {
        id: String,
        #[arg(long)]
        engine: Option<String>,
    },
    /// Print chapter progress and volume groups.
    Chapters,
    /// Retry a failed chapter.
    Retry { chapter_id: String },
    /// Print recent structured logs.
    Logs {
        #[arg(long, default_value_t = 40)]
        limit: usize,
    },
}

pub(crate) fn run_ctl(ws_dir: &std::path::Path, command: CtlCmd) -> Result<()> {
    let lock = bm_protocol::ConductorLock::read(ws_dir)
        .with_context(|| format!("reading .conductor.lock in {}", ws_dir.display()))?;
    let base = format!("http://127.0.0.1:{}", lock.port);
    let token = lock.auth_token;
    let rt = tokio::runtime::Runtime::new()?;
    let out: Value = rt.block_on(async move {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        let get = |path: String| {
            let http = http.clone();
            let url = format!("{base}{path}");
            let token = token.clone();
            async move {
                let resp = http
                    .get(url)
                    .bearer_auth(&token)
                    .send()
                    .await?
                    .error_for_status()?;
                Ok::<Value, anyhow::Error>(resp.json().await?)
            }
        };
        let post = |path: String, body: Value| {
            let http = http.clone();
            let url = format!("{base}{path}");
            let token = token.clone();
            async move {
                let resp = http
                    .post(url)
                    .bearer_auth(&token)
                    .json(&body)
                    .send()
                    .await?
                    .error_for_status()?;
                Ok::<Value, anyhow::Error>(resp.json().await?)
            }
        };
        match command {
            CtlCmd::Status => {
                let health = get("/health".to_owned()).await?;
                let workers = get("/workers".to_owned()).await?;
                Ok(json!({ "health": health, "workers": workers }))
            }
            CtlCmd::Run => post("/resume".to_owned(), json!({})).await,
            CtlCmd::Pause => post("/pause".to_owned(), json!({})).await,
            CtlCmd::Stop => post("/stop".to_owned(), json!({})).await,
            CtlCmd::Shutdown { workers } => {
                post("/shutdown".to_owned(), json!({ "shutdown_workers": workers })).await
            }
            CtlCmd::Workers => get("/workers".to_owned()).await,
            CtlCmd::SpawnLocal => post("/workers/local".to_owned(), json!({})).await,
            CtlCmd::Connect { id } => post(format!("/workers/{id}/connect"), json!({})).await,
            CtlCmd::Disconnect { id } => post(format!("/workers/{id}/disconnect"), json!({})).await,
            CtlCmd::ShutdownWorker { id } => {
                post(format!("/workers/{id}/shutdown"), json!({})).await
            }
            CtlCmd::Drain { id } => post(format!("/workers/{id}/drain"), json!({})).await,
            CtlCmd::Recheck { id } => post(format!("/workers/{id}/recheck"), json!({})).await,
            CtlCmd::InstallEngine { id, engine } => {
                let body = match engine {
                    Some(engine) => json!({ "engine": engine }),
                    None => json!({}),
                };
                post(format!("/workers/{id}/install-engine"), body).await
            }
            CtlCmd::Chapters => get("/chapters".to_owned()).await,
            CtlCmd::Retry { chapter_id } => {
                post(format!("/chapters/{chapter_id}/retry"), json!({})).await
            }
            CtlCmd::Logs { limit } => get(format!("/logs?limit={limit}")).await,
        }
    })?;
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

