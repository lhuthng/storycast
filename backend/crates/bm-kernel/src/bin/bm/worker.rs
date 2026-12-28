//! `bm worker` subcommands and worker serve loop.

use anyhow::{Context, Result};
use bm_kernel::{Cache, Ended, JoinToken, ProvisionOptions, Tier, Worker};
use clap::Subcommand;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(crate) enum WorkerCmd {
    /// Print the join token of the conductor listening under `--root`.
    Token {
        /// The GitHub repository the token names.
        #[arg(long)]
        repo: Option<String>,
    },
    /// Join a conductor from a join token and start working.
    Join {
        token: String,
        /// What the conductor calls this worker; by default the host name.
        #[arg(long)]
        name: Option<String>,
        /// A preferred job tier, in priority order.
        #[arg(long)]
        prefer: Vec<String>,
        /// A cap on concurrent jobs.
        #[arg(long)]
        max_jobs: Option<u16>,
    },
    /// Install and start a worker on a remote host over SSH.
    Provision {
        /// The remote host, as `user@host`.
        host: String,
        /// What the conductor calls this worker; defaults to the remote host name.
        #[arg(long)]
        name: Option<String>,
        /// The conductor address the worker joins; defaults to `conductor.json`.
        #[arg(long)]
        at: Option<String>,
        /// The remote directory.
        #[arg(long, default_value = "~/bm-worker")]
        dir: String,
        /// The GitHub repository that publishes releases.
        #[arg(long, default_value = "lhuthng/storycast")]
        repo: String,
        /// Install or restart a user service for the worker.
        #[arg(long)]
        service: bool,
        /// The SSH private key path (`-i <path>`).
        #[arg(long)]
        identity_file: Option<String>,
        /// A join token to use instead of `<root>/conductor.json`.
        #[arg(long)]
        token: Option<String>,
    },
    /// Check this worker has a TTS engine's models and `bm-tts`.
    Setup {
        /// The engine name under `origins/engines`.
        #[arg(long)]
        engine: String,
    },
}


pub(crate) fn pin_from_root(root: &std::path::Path) -> Result<String> {
    let path = root.join("conductor.json");
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("a worker needs --pin (or {} with tls_pin)", path.display()))?;
    let info: Value = serde_json::from_str(&text)?;
    Ok(info
        .get("tls_pin")
        .and_then(Value::as_str)
        .context("conductor.json names a tls_pin")?
        .to_owned())
}

pub(crate) fn parse_tiers(names: &[String]) -> Result<Vec<Tier>> {
    names
        .iter()
        .map(|name| Tier::parse(name).with_context(|| format!("unknown tier: {name}")))
        .collect()
}

pub(crate) fn default_worker_name() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "worker".to_owned())
}

pub(crate) struct WorkerSettings {
    pub(crate) root: PathBuf,
    pub(crate) origins: PathBuf,
    pub(crate) at: String,
    pub(crate) name: String,
    pub(crate) secret: String,
    pub(crate) pin: String,
    pub(crate) cache: Option<PathBuf>,
    pub(crate) runtime: Vec<String>,
    pub(crate) prefer: Vec<Tier>,
    pub(crate) max_jobs: Option<u16>,
    pub(crate) disable: Vec<String>,
    pub(crate) once: bool,
    pub(crate) retry_secs: u64,
    pub(crate) auto_update: bool,
}

pub(crate) fn serve_worker(settings: WorkerSettings) -> Result<()> {
    let cache_dir = settings.cache.unwrap_or_else(|| settings.root.join("cache"));
    std::fs::create_dir_all(&cache_dir)?;
    let cache = Cache::open(&cache_dir, u64::MAX);
    let capabilities = bm_kernel::detect_capabilities(&settings.origins, &[]);
    let worker = Worker::new(
        &settings.at,
        &settings.name,
        &settings.secret,
        cache,
        settings.runtime,
    )
    .origins(settings.origins)
    .pin(&settings.pin)
    .prefer(settings.prefer)
    .max_jobs(settings.max_jobs)
    .capabilities(capabilities)
    .disable(settings.disable)
    .auto_update(settings.auto_update);
    loop {
        match worker.serve(&mut std::io::stdout().lock())? {
            Ended::Refused(why) => {
                eprintln!("refused: {why}");
                std::process::exit(1);
            }
            Ended::Update { tag, repo, why } => {
                eprintln!("update: {why}; switching to {tag}");
                bm_kernel::update(&settings.root, Some(&tag), Some(&repo))?;
                bm_kernel::reexec()?;
                return Ok(());
            }
            Ended::Bye(why) if settings.once || why.starts_with("shutdown") => {
                eprintln!("bye: {why}");
                return Ok(());
            }
            Ended::Bye(why) => {
                eprintln!(
                    "bye: {why}; waiting to join again in {}s",
                    settings.retry_secs
                );
                std::thread::sleep(std::time::Duration::from_secs(settings.retry_secs));
            }
            Ended::Lost(why) if settings.once => {
                eprintln!("lost the conductor: {why}");
                std::process::exit(1);
            }
            Ended::Lost(why) => {
                eprintln!(
                    "lost the conductor: {why}; joining again in {}s",
                    settings.retry_secs
                );
                std::thread::sleep(std::time::Duration::from_secs(settings.retry_secs));
            }
        }
    }
}


pub(crate) fn worker_command(
    command: WorkerCmd,
    root: &std::path::Path,
    origins: &std::path::Path,
) -> Result<()> {
    match command {
        WorkerCmd::Token { repo } => {
            let mut token = JoinToken::from_root(root)?;
            if let Some(repo) = repo {
                token.repo = repo;
            }
            println!("{}", token.encode());
            Ok(())
        }
        WorkerCmd::Join {
            token,
            name,
            prefer,
            max_jobs,
        } => {
            let token = JoinToken::decode(&token)?;
            token.write(root)?;
            let prefer = parse_tiers(&prefer)?;
            serve_worker(WorkerSettings {
                root: root.to_path_buf(),
                origins: origins.to_path_buf(),
                at: token.at.clone(),
                name: name.unwrap_or_else(default_worker_name),
                secret: token.secret.clone(),
                pin: token.pin.clone(),
                cache: None,
                runtime: Vec::new(),
                prefer,
                max_jobs,
                disable: Vec::new(),
                once: false,
                retry_secs: 5,
                auto_update: true,
            })
        }
        WorkerCmd::Provision {
            host,
            name,
            at,
            dir,
            repo,
            service,
            identity_file,
            token,
        } => {
            let options = ProvisionOptions {
                host,
                name,
                at,
                dir,
                repo,
                service,
                identity_file,
                root: root.to_path_buf(),
            };
            let report = if let Some(token) = token {
                let token = JoinToken::decode(&token)?;
                bm_kernel::provision_with_token(&options, &token)?
            } else {
                bm_kernel::provision(&options)?
            };
            println!("{report}");
            Ok(())
        }
        WorkerCmd::Setup { engine } => {
            let report = bm_kernel::setup_engine(root, origins, &engine)?;
            println!("{report}");
            Ok(())
        }
    }
}

