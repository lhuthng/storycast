//! `bm`: the command line of the remade pipeline.

use anyhow::{bail, Context, Result};
use bm_kernel::{
    Cache, Ended, Inductor, JoinToken, Listen, LogKind, Op, OpClass, OpResult, ProvisionOptions,
    Target, Tier, Unit, Worker, Workspace,
};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

/// The storycast pipeline: one command runs it, the rest looks or steps in.
#[derive(Parser)]
#[command(name = "bm", disable_version_flag = true)]
struct Cli {
    /// The directory that holds `workspaces/`.
    #[arg(long, global = true, default_value = ".")]
    root: PathBuf,
    /// Shared Storycast Store (`STORYCAST_HOME`) for `origins/`, `library/`, and `config.json`.
    #[arg(long, global = true, env = "STORYCAST_HOME")]
    home: Option<PathBuf>,
    /// The folder that holds the script library; by default `<home|root>/library`.
    #[arg(long, global = true)]
    library: Option<PathBuf>,
    /// The folder that holds model origins; by default `<home|root>/origins`.
    #[arg(long, global = true)]
    origins: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Make a workspace from a JSON config file.
    Create {
        name: String,
        /// A JSON object merged over the workspace's default settings.
        #[arg(long)]
        config: PathBuf,
        /// Create the workspace directly inside this directory instead of `<root>/workspaces/<name>`.
        #[arg(long)]
        at: Option<PathBuf>,
    },
    /// Workspaces.
    Ws {
        #[command(subcommand)]
        command: Ws,
    },
    /// What a workspace holds.
    Status { name: String },
    /// Settings.
    Settings {
        #[command(subcommand)]
        command: Settings,
    },
    /// Run the pipeline on a book. It goes by itself; every other command looks or steps in.
    Run {
        name: String,
        /// The first chapter of the range, by id or by its place in the book.
        #[arg(long)]
        first: Option<String>,
        /// The last chapter of the range, by id or by its place in the book.
        #[arg(long)]
        last: Option<String>,
        /// Stop after this step.
        #[arg(long, default_value = "merge.mix")]
        until: bm_kernel::StepId,
        /// Show what would run, and run nothing.
        #[arg(long)]
        plan: bool,
        /// Also run stale crawl and digest jobs. By default they stay cached.
        #[arg(long)]
        stale: bool,
        /// Listen for workers on this address, `host:port`, for the length of the run.
        #[arg(long)]
        listen: Option<String>,
        /// With `--listen`, how long to wait for a worker before a job runs here.
        #[arg(long, default_value_t = 30)]
        wait: u64,
        /// With `--listen`, the join secret; by default the one in `<root>/join-secret`.
        #[arg(long)]
        secret: Option<String>,
    },
    /// Stop a run that listens under `--root`.
    Stop { name: String },
    /// Redo one chapter from the step that failed on it, or from `--from`.
    Retry {
        name: String,
        /// The chapter, by its id or by its place in the book.
        chapter: String,
        #[arg(long)]
        from: Option<bm_kernel::StepId>,
        /// Show what would become stale, and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Secrets in a workspace's container.
    Secret {
        #[command(subcommand)]
        command: Secret,
    },
    /// The book's cast: show it, set or pin a voice, or let render.cast fill it.
    Cast {
        #[command(subcommand)]
        command: Cast,
    },
    /// TTS takes: reroll a line, or pin a take.
    Take {
        #[command(subcommand)]
        command: Take,
    },
    /// Read the book's chapter tree again, for a serial that went on. A chapter that is new gets work; the rest keeps what it has.
    Recrawl {
        name: String,
        /// Forget only the tree, and read it again on the next run.
        #[arg(long)]
        outline: bool,
    },
    /// Run steps for an inductor: join it, take jobs, hand results back.
    #[command(args_conflicts_with_subcommands = true)]
    Worker {
        #[command(subcommand)]
        command: Option<WorkerCmd>,
        #[command(flatten)]
        run: WorkerRunArgs,
    },
    /// Print the build identity: version, commit, target and release tag.
    Version {
        /// Print the fields as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the resolved global configuration (`config.default.json` + `<home>/config.json` + env).
    Config,
    /// Run a persistent HTTP/JSON + SSE inductor daemon for one workspace directory.
    Inductor {
        /// Path to the workspace directory (or a `.storycast` descriptor file).
        #[arg(long)]
        workspace: PathBuf,
        /// HTTP/SSE bind address (defaults to `127.0.0.1:0` for ephemeral port).
        #[arg(long, default_value = "127.0.0.1:0")]
        bind: String,
    },
    /// Control a running workspace Inductor over `.inductor.lock` (full CLI parity with the app).
    Ctl {
        /// Workspace directory containing `.inductor.lock`.
        #[arg(long)]
        workspace: PathBuf,
        #[command(subcommand)]
        command: CtlCmd,
    },
    /// Show an artifact of a chapter, by the chapter's id or its place in the book.
    Show {
        name: String,
        chapter: String,
        contract: String,
        /// With `prompt`: the step, then the part (1 by default). With a part
        /// contract: the part (1 by default).
        #[arg(trailing_var_arg = true)]
        rest: Vec<String>,
    },
    /// The functions a workspace can reach.
    Fn {
        #[command(subcommand)]
        command: Fn,
    },
    /// The script library: show its index, grouped by stage and step.
    Library {
        #[command(subcommand)]
        command: LibraryCmd,
    },
    /// The script chain at one point: core first, then recipe packages, then workspace scripts.
    Chain { name: String, point: String },
    /// The book's bible.
    Bible {
        #[command(subcommand)]
        command: Bible,
    },
}

#[derive(Subcommand)]
enum CtlCmd {
    /// Print Inductor health and connected workers.
    Status,
    /// Start or resume the pipeline run.
    Run,
    /// Pause scheduling new jobs (let in-flight finish).
    Pause,
    /// Cancel in-flight jobs and return to idle.
    Stop,
    /// Gracefully shut down the Inductor (and optionally its workers).
    Shutdown {
        #[arg(long)]
        workers: bool,
    },
    /// List live workers.
    Workers,
    /// Spawn a local worker connected to this Inductor.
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

#[derive(Subcommand)]
enum Bible {
    /// Show the current bible, or the bible as of one chapter.
    Show {
        name: String,
        /// The chapter, by its id or by its place in the book.
        #[arg(long)]
        at: Option<String>,
    },
}

#[derive(Args, Debug, Default)]
struct WorkerRunArgs {
    /// The inductor, as `host:port`.
    #[arg(long)]
    at: Option<String>,
    /// What the inductor calls this worker.
    #[arg(long, default_value = "worker")]
    name: String,
    /// The join secret; by default the one in the file `--secret-file` names.
    #[arg(long)]
    secret: Option<String>,
    /// A file that holds the join secret.
    #[arg(long)]
    secret_file: Option<PathBuf>,
    /// The inductor's TLS certificate SHA-256 fingerprint (defaults to `<root>/inductor.json`).
    #[arg(long)]
    pin: Option<String>,
    /// Where this worker keeps blobs; by default `<root>/cache`.
    #[arg(long)]
    cache: Option<PathBuf>,
    /// A runtime this worker has, besides the kernel's own steps.
    #[arg(long)]
    runtime: Vec<String>,
    /// A preferred job tier, in priority order: `heavy`, `medium`, `light`, `tiny`.
    #[arg(long)]
    prefer: Vec<String>,
    /// A cap on concurrent jobs.
    #[arg(long)]
    max_jobs: Option<u16>,
    /// A capability to keep off this worker, such as `tts:chatterbox`.
    #[arg(long)]
    disable: Vec<String>,
    /// Apply an inductor's update request (the default).
    #[arg(long)]
    auto_update: bool,
    /// Refuse an inductor's update request instead of applying it.
    #[arg(long)]
    no_auto_update: bool,
    /// Leave when the inductor says goodbye, instead of waiting to join again.
    #[arg(long)]
    once: bool,
    /// How long to wait before joining again after the connection is lost.
    #[arg(long, default_value_t = 5)]
    retry_secs: u64,
}

#[derive(Subcommand)]
enum WorkerCmd {
    /// Print the join token of the inductor listening under `--root`.
    Token {
        /// The GitHub repository the token names.
        #[arg(long)]
        repo: Option<String>,
    },
    /// Join an inductor from a join token and start working.
    Join {
        token: String,
        /// What the inductor calls this worker; by default the host name.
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
        /// What the inductor calls this worker; defaults to the remote host name.
        #[arg(long)]
        name: Option<String>,
        /// The inductor address the worker joins; defaults to `inductor.json`.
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
    },
    /// Check this worker has a TTS engine's models and `bm-tts`.
    Setup {
        /// The engine name under `origins/engines`.
        #[arg(long)]
        engine: String,
    },
}

#[derive(Subcommand)]
enum Ws {
    /// List the workspaces.
    Ls,
}

#[derive(Subcommand)]
enum Settings {
    /// Print one value, or all of them.
    Get { name: String, path: Option<String> },
    /// Set one value. VALUE is JSON; a word that is not JSON is taken as a string.
    Set {
        name: String,
        path: String,
        value: String,
        /// Show what would change, and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum Cast {
    /// Print the current cast.
    Show { name: String },
    /// Set and pin one entity's voice.
    Set {
        name: String,
        entity: String,
        voice: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Pin one entity's existing or given voice.
    Pin {
        name: String,
        entity: String,
        voice: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Let render.cast fill one entity again, or all non-pinned entries.
    Recast {
        name: String,
        entity: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum Take {
    /// Reroll one line: raise its salt and forget its take from render.speak.
    Reroll {
        name: String,
        chapter: String,
        line: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Pin the take hash for one line.
    Pin {
        name: String,
        chapter: String,
        line: String,
        take: String,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum Secret {
    /// Store a secret, read from the first line of standard input.
    Set { name: String, key: String },
    /// Whether the workspace's container holds a secret by that name.
    Has { name: String, key: String },
}

#[derive(Subcommand)]
enum Fn {
    /// Every script the book's workspace can reach, and the packages they come from.
    Ls { name: String },
    /// What is attached at a point of that workspace, in the order it runs.
    Chain { name: String, point: String },
}

#[derive(Subcommand)]
enum LibraryCmd {
    /// Show the library index, grouped by stage and step; with --write, also write index.json.
    Index {
        #[arg(long)]
        write: bool,
    },
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 2 && args[1] == "--version" {
        println!("{}", bm_kernel::version_text());
        return Ok(());
    }
    let cli = Cli::parse();
    let root = cli.root;
    let store_paths = bm_kernel::StorePaths::from_root_or_home(&root, cli.home.as_deref());
    let library_path = cli.library.unwrap_or(store_paths.library.clone());
    let origins_path = cli.origins.unwrap_or(store_paths.origins.clone());
    let mut inductor = Inductor::new(&root, &library_path).origins(&origins_path);
    let result =
        match cli.command {
            Command::Config => {
                let resolved = store_paths.config()?;
                println!("{}", serde_json::to_string_pretty(&resolved)?);
                return Ok(());
            }
            Command::Inductor { workspace, bind } => {
                let ws_dir = if workspace.is_file() {
                    let desc = bm_kernel::WorkspaceDescriptor::read(&workspace)?;
                    desc.resolve_local_dir(&workspace)
                        .with_context(|| format!("{} is not a local workspace", workspace.display()))?
                } else {
                    workspace
                };
                let secret = bm_kernel::new_secret();
                let server = bm_kernel::InductorServer::new(ws_dir, store_paths, secret)?;
                let rt = tokio::runtime::Runtime::new()?;
                rt.block_on(async move {
                    let handle = server.bind(&bind).await?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "address": handle.addr().to_string(),
                            "inductor_id": handle.inductor_id(),
                            "auth_token": handle.auth_token(),
                        }))?
                    );
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = handle.wait_for_shutdown() => {}
                    }
                    handle.shutdown();
                    Ok::<(), anyhow::Error>(())
                })?;
                return Ok(());
            }
            Command::Ctl { workspace, command } => {
                let ws_dir = if workspace.is_absolute() {
                    workspace
                } else {
                    std::env::current_dir()?.join(workspace)
                };
                return run_ctl(&ws_dir, command);
            }
            Command::Create { name, config, at } => {
                let text = std::fs::read_to_string(&config)
                    .with_context(|| format!("reading {}", config.display()))?;
                let value: Value = serde_json::from_str(&text)
                    .with_context(|| format!("{} is not valid JSON", config.display()))?;
                if !value.is_object() {
                    bail!("{} does not hold a JSON object", config.display());
                }
                match at {
                    Some(dir) => Workspace::create_at(&dir, &name, &value)?,
                    None => Workspace::create_with(&root, &name, &value)?,
                };
                println!("{name}");
                return Ok(());
            }
            Command::Ws { command: Ws::Ls } => {
                for name in Workspace::list(&root)? {
                    println!("{name}");
                }
                return Ok(());
            }
            Command::Status { name } => inductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "status".to_owned(),
                    args: json!({}),
                },
                false,
            )?,
            Command::Settings {
                command: Settings::Get { name, path },
            } => inductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "settings".to_owned(),
                    args: match path {
                        Some(path) => json!({ "path": path }),
                        None => json!({}),
                    },
                },
                false,
            )?,
            Command::Settings {
                command:
                    Settings::Set {
                        name,
                        path,
                        value,
                        dry_run,
                    },
            } => inductor.apply(
                &Op::Edit {
                    workspace: name,
                    target: Target::Settings,
                    action: "set".to_owned(),
                    payload: json!({ "path": path, "value": parse_value(&value) }),
                },
                dry_run,
            )?,
            Command::Cast { command } => match command {
                Cast::Show { name } => inductor.apply(
                    &Op::Read {
                        workspace: name,
                        query: "cast".to_owned(),
                        args: json!({}),
                    },
                    false,
                )?,
                Cast::Set {
                    name,
                    entity,
                    voice,
                    dry_run,
                } => inductor.apply(
                    &Op::Edit {
                        workspace: name,
                        target: Target::Cast,
                        action: "set".to_owned(),
                        payload: json!({ "entity": entity, "voice": voice }),
                    },
                    dry_run,
                )?,
                Cast::Pin {
                    name,
                    entity,
                    voice,
                    dry_run,
                } => inductor.apply(
                    &Op::Edit {
                        workspace: name,
                        target: Target::Cast,
                        action: "pin".to_owned(),
                        payload: match voice {
                            Some(voice) => json!({ "entity": entity, "voice": voice }),
                            None => json!({ "entity": entity }),
                        },
                    },
                    dry_run,
                )?,
                Cast::Recast {
                    name,
                    entity,
                    dry_run,
                } => inductor.apply(
                    &Op::Edit {
                        workspace: name,
                        target: Target::Cast,
                        action: "recast".to_owned(),
                        payload: match entity {
                            Some(entity) => json!({ "entity": entity }),
                            None => json!({}),
                        },
                    },
                    dry_run,
                )?,
            },
            Command::Take { command } => match command {
                Take::Reroll {
                    name,
                    chapter,
                    line,
                    dry_run,
                } => inductor.apply(
                    &Op::Edit {
                        workspace: name,
                        target: Target::Settings,
                        action: "take_reroll".to_owned(),
                        payload: json!({ "chapter": chapter, "line": line }),
                    },
                    dry_run,
                )?,
                Take::Pin {
                    name,
                    chapter,
                    line,
                    take,
                    dry_run,
                } => inductor.apply(
                    &Op::Edit {
                        workspace: name,
                        target: Target::Settings,
                        action: "take_pin".to_owned(),
                        payload: json!({ "chapter": chapter, "line": line, "take": take }),
                    },
                    dry_run,
                )?,
            },
            Command::Show {
                name,
                chapter,
                contract,
                rest,
            } => {
                let (query, args) = if contract == "prompt" {
                    let step = rest.first().cloned().context("show prompt needs a step")?;
                    let part: u16 = match rest.get(1) {
                        Some(text) => text.parse().context("the part is a number")?,
                        None => 1,
                    };
                    (
                        "prompt".to_owned(),
                        json!({ "chapter": chapter, "step": step, "part": part }),
                    )
                } else {
                    let mut args = json!({ "chapter": chapter, "contract": contract });
                    if matches!(contract.as_str(), "Take" | "TakeSpec") {
                        if let Some(text) = rest.first() {
                            args["line"] = json!(text);
                        }
                    } else if let Some(text) = rest.first() {
                        let part: u16 = text.parse().context("the part is a number")?;
                        args["part"] = json!(part);
                    }
                    ("show".to_owned(), args)
                };
                inductor.apply(
                    &Op::Read {
                        workspace: name,
                        query,
                        args,
                    },
                    false,
                )?
            }
            Command::Fn {
                command: Fn::Ls { name },
            } => inductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "functions".to_owned(),
                    args: json!({}),
                },
                false,
            )?,
            Command::Fn {
                command: Fn::Chain { name, point },
            } => inductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "chain".to_owned(),
                    args: json!({ "point": point }),
                },
                false,
            )?,
            Command::Library {
                command: LibraryCmd::Index { write },
            } => {
                let library = bm_kernel::Library::open(&library_path);
                let index = if write {
                    library.write_index()?
                } else {
                    library.index()?
                };
                println!("{}", serde_json::to_string_pretty(&index)?);
                return Ok(());
            }
            Command::Chain { name, point } => inductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "script_chain".to_owned(),
                    args: json!({ "point": point }),
                },
                false,
            )?,
            Command::Bible {
                command: Bible::Show { name, at },
            } => inductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "bible".to_owned(),
                    args: match at {
                        Some(at) => json!({ "at": at }),
                        None => json!({}),
                    },
                },
                false,
            )?,
            Command::Run {
                name,
                first,
                last,
                until,
                plan,
                stale,
                listen,
                wait,
                secret,
            } => {
                if let Some(address) = listen {
                    let secret = match secret {
                        Some(secret) => secret,
                        None => {
                            let path = root.join("join-secret");
                            if !path.exists() {
                                std::fs::create_dir_all(&root)?;
                                std::fs::write(&path, format!("{}\n", bm_kernel::new_secret()))?;
                            }
                            std::fs::read_to_string(&path)
                                .with_context(|| format!("reading {}", path.display()))?
                                .trim()
                                .to_owned()
                        }
                    };
                    inductor = inductor.listen(Listen {
                        address,
                        secret,
                        wait: Duration::from_secs(wait),
                    });
                }
                inductor.apply(
                    &Op::Run {
                        workspace: name,
                        first,
                        last,
                        until,
                        mode: if plan {
                            bm_kernel::Mode::Plan
                        } else {
                            bm_kernel::Mode::Go
                        },
                        stale,
                    },
                    false,
                )?
            }
            Command::Stop { name } => {
                let stopped = bm_kernel::stop(&root, &name)?;
                println!("stopped {stopped}");
                return Ok(());
            }
            Command::Retry {
                name,
                chapter,
                from,
                dry_run,
            } => {
                let ws = Workspace::open(&root, &name)?;
                let id = ws.chapter(&chapter)?;
                let unit = Unit::Chapter { id };
                let from =
                    match from {
                        Some(from) => from,
                        None => {
                            let newest = ws.ledger().events().iter().rev().find_map(|event| {
                                match &event.kind {
                                    LogKind::Failed {
                                        failure, unit: at, ..
                                    } if *at == unit => Some(failure.blame),
                                    _ => None,
                                }
                            });
                            match newest {
                                Some(step) => step,
                                None => bail!("chapter {chapter} has nothing to retry"),
                            }
                        }
                    };
                inductor.apply(
                    &Op::Redo {
                        workspace: name,
                        from,
                        units: vec![unit],
                    },
                    dry_run,
                )?
            }
            Command::Secret {
                command: Secret::Set { name, key },
            } => {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                let line = line.strip_suffix('\n').unwrap_or(&line);
                let value = line.strip_suffix('\r').unwrap_or(line);
                if value.is_empty() {
                    bail!("the value is empty");
                }
                bm_kernel::secret_set(&root, &name, &key, value)?;
                println!("set {key}");
                return Ok(());
            }
            Command::Secret {
                command: Secret::Has { name, key },
            } => {
                let found = bm_kernel::secret_has(&root, &name, &key)?;
                println!("{}", if found { "yes" } else { "no" });
                return Ok(());
            }
            Command::Recrawl { name, outline } => {
                if !outline {
                    bail!("not built yet: recrawl without --outline");
                }
                inductor.apply(
                    &Op::Redo {
                        workspace: name,
                        from: bm_kernel::StepId::CrawlDiscover,
                        units: vec![Unit::Book],
                    },
                    false,
                )?
            }
            Command::Version { json: false } => {
                println!("{}", bm_kernel::version_text());
                return Ok(());
            }
            Command::Version { json: true } => {
                println!("{}", serde_json::to_string_pretty(&bm_kernel::version_json())?);
                return Ok(());
            }
            Command::Worker { command, run } => {
                if let Some(command) = command {
                    return worker_command(command, &root, &origins_path);
                }
                let at = run.at.clone().context("--at is required")?;
                let secret = match run.secret {
                    Some(secret) => secret,
                    None => match run.secret_file {
                        Some(path) => std::fs::read_to_string(&path)
                            .with_context(|| format!("reading {}", path.display()))?
                            .trim()
                            .to_owned(),
                        None => bail!("a worker needs --secret or --secret-file"),
                    },
                };
                let pin = match run.pin {
                    Some(pin) => pin,
                    None => pin_from_root(&root)?,
                };
                serve_worker(WorkerSettings {
                    root,
                    origins: origins_path,
                    at,
                    name: run.name,
                    secret,
                    pin,
                    cache: run.cache,
                    runtime: run.runtime,
                    prefer: parse_tiers(&run.prefer)?,
                    max_jobs: run.max_jobs,
                    disable: run.disable,
                    once: run.once,
                    retry_secs: run.retry_secs,
                    auto_update: !run.no_auto_update,
                })?;
                return Ok(());
            }
        };
    println!("{}", serde_json::to_string_pretty(&result)?);
    if went_wrong(&result) {
        std::process::exit(1);
    }
    Ok(())
}

fn pin_from_root(root: &std::path::Path) -> Result<String> {
    let path = root.join("inductor.json");
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("a worker needs --pin (or {} with tls_pin)", path.display()))?;
    let info: Value = serde_json::from_str(&text)?;
    Ok(info
        .get("tls_pin")
        .and_then(Value::as_str)
        .context("inductor.json names a tls_pin")?
        .to_owned())
}

fn parse_tiers(names: &[String]) -> Result<Vec<Tier>> {
    names
        .iter()
        .map(|name| Tier::parse(name).with_context(|| format!("unknown tier: {name}")))
        .collect()
}

fn default_worker_name() -> String {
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

struct WorkerSettings {
    root: PathBuf,
    origins: PathBuf,
    at: String,
    name: String,
    secret: String,
    pin: String,
    cache: Option<PathBuf>,
    runtime: Vec<String>,
    prefer: Vec<Tier>,
    max_jobs: Option<u16>,
    disable: Vec<String>,
    once: bool,
    retry_secs: u64,
    auto_update: bool,
}

fn serve_worker(settings: WorkerSettings) -> Result<()> {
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
                eprintln!("lost the inductor: {why}");
                std::process::exit(1);
            }
            Ended::Lost(why) => {
                eprintln!(
                    "lost the inductor: {why}; joining again in {}s",
                    settings.retry_secs
                );
                std::thread::sleep(std::time::Duration::from_secs(settings.retry_secs));
            }
        }
    }
}

fn run_ctl(ws_dir: &std::path::Path, command: CtlCmd) -> Result<()> {
    let lock = bm_protocol::InductorLock::read(ws_dir)
        .with_context(|| format!("reading .inductor.lock in {}", ws_dir.display()))?;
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

fn worker_command(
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
        } => {
            let report = bm_kernel::provision(&ProvisionOptions {
                host,
                name,
                at,
                dir,
                repo,
                service,
                identity_file: None,
                root: root.to_path_buf(),
            })?;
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

/// Whether a go run failed chapters, or stopped: then the exit code says so.
fn went_wrong(result: &OpResult) -> bool {
    let failed = result
        .output
        .get("failed")
        .and_then(Value::as_array)
        .is_some_and(|failed| !failed.is_empty());
    let stopped = result
        .output
        .get("stopped")
        .is_some_and(|stopped| !stopped.is_null());
    result.class == OpClass::Run && (failed || stopped)
}

/// JSON when it parses, and the text itself as a string otherwise.
fn parse_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::String(text.to_owned()))
}
