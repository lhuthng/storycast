//! `bm`: the command line of the remade pipeline.

use anyhow::{bail, Context, Result};
use bm_kernel::{Conductor, Listen, LogKind, Op, OpClass, OpResult, Target, Unit, Workspace};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};

pub(crate) mod ctl;
pub(crate) mod host;
pub(crate) mod import;
pub(crate) mod pack;
pub(crate) mod worker;

use ctl::{run_ctl, CtlCmd};
use std::path::PathBuf;
use std::time::Duration;
use worker::{parse_tiers, pin_from_root, serve_worker, worker_command, WorkerCmd, WorkerSettings};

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
    /// The conductor, as `host:port`.
    #[arg(long)]
    at: Option<String>,
    /// What the conductor calls this worker.
    #[arg(long, default_value = "worker")]
    name: String,
    /// The join secret; by default the one in the file `--secret-file` names.
    #[arg(long)]
    secret: Option<String>,
    /// A file that holds the join secret.
    #[arg(long)]
    secret_file: Option<PathBuf>,
    /// The conductor's TLS certificate SHA-256 fingerprint (defaults to `<root>/conductor.json`).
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
    /// Apply a conductor's update request (the default).
    #[arg(long)]
    auto_update: bool,
    /// Refuse a conductor's update request instead of applying it.
    #[arg(long)]
    no_auto_update: bool,
    /// Leave when the conductor says goodbye, instead of waiting to join again.
    #[arg(long)]
    once: bool,
    /// How long to wait before joining again after the connection is lost.
    #[arg(long, default_value_t = 5)]
    retry_secs: u64,
}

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
    /// Import a local EPUB, TXT, Markdown file, or folder into a workspace.
    Import(import::ImportArgs),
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
    /// Run steps for a conductor (musician): join it, take jobs, hand results back.
    #[command(args_conflicts_with_subcommands = true, visible_alias = "musician")]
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
    /// Run a persistent HTTP/JSON + SSE conductor daemon for one workspace directory.
    Conductor {
        /// Path to the workspace directory (or a `.storycast` descriptor file).
        #[arg(long)]
        workspace: PathBuf,
        /// HTTP/SSE bind address (defaults to `127.0.0.1:0` for ephemeral port).
        #[arg(long, default_value = "127.0.0.1:0")]
        bind: String,
    },
    /// Control a running workspace Conductor over `.conductor.lock` (full CLI parity with the app).
    Ctl {
        /// Workspace directory containing `.conductor.lock`.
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
    /// List, stage, and install R2 registry packs.
    Pack {
        #[command(subcommand)]
        command: pack::PackCmd,
    },
    /// Preflight host resources and required tools.
    Host {
        #[command(subcommand)]
        command: host::HostCmd,
    },
    /// Inspect a binary `.sco` Score file (summary or WebVTT captions).
    Inspect {
        path: PathBuf,
        /// Print WebVTT captions instead of the score summary.
        #[arg(long)]
        vtt: bool,
    },
}

#[derive(Subcommand)]
enum Ws {
    /// List the workspaces.
    Ls,
    /// Reset a workspace: clear its ledger, store, output and logs, keeping settings and scripts.
    Reset {
        name: String,
        /// Keep the latest Cast artifact so render.cast keeps its voices.
        #[arg(long)]
        keep_cast: bool,
        /// Keep the crawled Book and text artifacts and their store blobs.
        #[arg(long)]
        keep_crawl: bool,
    },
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
    let mut conductor = Conductor::new(&root, &library_path).origins(&origins_path);
    let result =
        match cli.command {
            Command::Config => {
                let resolved = store_paths.config()?;
                println!("{}", serde_json::to_string_pretty(&resolved)?);
                return Ok(());
            }
            Command::Pack { command } => {
                let store_dir = store_paths.store_dir.clone();
                let registry_url =
                    bm_protocol::resolve_config(Some(&store_dir))?.registry_url;
                return pack::run(command, &store_dir, registry_url);
            }
            Command::Host { command } => {
                return host::run(command);
            }
            Command::Inspect { path, vtt } => {
                let bytes = std::fs::read(&path)
                    .with_context(|| format!("read {}", path.display()))?;
                let score = bm_score::Score::decode(&bytes)
                    .map_err(|e| anyhow::anyhow!("decode {}: {e}", path.display()))?;
                if vtt {
                    let tl = score.resolve(&bm_score::PlaybackControls::default());
                    print!("{}", tl.to_webvtt());
                } else {
                    println!("{}", score.summary());
                }
                return Ok(());
            }
            Command::Conductor { workspace, bind } => {
                let ws_dir = if workspace.is_file() {
                    let desc = bm_kernel::WorkspaceDescriptor::read(&workspace)?;
                    desc.resolve_local_dir(&workspace)
                        .with_context(|| format!("{} is not a local workspace", workspace.display()))?
                } else {
                    workspace
                };
                let secret = bm_kernel::new_secret();
                let server = bm_kernel::ConductorServer::new(ws_dir, store_paths, secret)?;
                let rt = tokio::runtime::Runtime::new()?;
                rt.block_on(async move {
                    let handle = server.bind(&bind).await?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "address": handle.addr().to_string(),
                            "conductor_id": handle.conductor_id(),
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
            Command::Import(args) => {
                return import::run_import(&root, args);
            }
            Command::Ws { command } => match command {
                Ws::Ls => {
                    for name in Workspace::list(&root)? {
                        println!("{name}");
                    }
                    return Ok(());
                }
                Ws::Reset {
                    name,
                    keep_cast,
                    keep_crawl,
                } => {
                    let summary = bm_kernel::reset(
                        &root,
                        &name,
                        bm_kernel::ResetOptions {
                            keep_cast,
                            keep_crawl,
                        },
                    )?;
                    println!("{}", serde_json::to_string_pretty(&summary)?);
                    return Ok(());
                }
            },
            Command::Status { name } => conductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "status".to_owned(),
                    args: json!({}),
                },
                false,
            )?,
            Command::Settings {
                command: Settings::Get { name, path },
            } => conductor.apply(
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
            } => conductor.apply(
                &Op::Edit {
                    workspace: name,
                    target: Target::Settings,
                    action: "set".to_owned(),
                    payload: json!({ "path": path, "value": parse_value(&value) }),
                },
                dry_run,
            )?,
            Command::Cast { command } => match command {
                Cast::Show { name } => conductor.apply(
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
                } => conductor.apply(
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
                } => conductor.apply(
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
                } => conductor.apply(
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
                } => conductor.apply(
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
                } => conductor.apply(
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
                conductor.apply(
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
            } => conductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "functions".to_owned(),
                    args: json!({}),
                },
                false,
            )?,
            Command::Fn {
                command: Fn::Chain { name, point },
            } => conductor.apply(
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
            Command::Chain { name, point } => conductor.apply(
                &Op::Read {
                    workspace: name,
                    query: "script_chain".to_owned(),
                    args: json!({ "point": point }),
                },
                false,
            )?,
            Command::Bible {
                command: Bible::Show { name, at },
            } => conductor.apply(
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
                    conductor = conductor.listen(Listen {
                        address,
                        secret,
                        wait: Duration::from_secs(wait),
                    });
                }
                conductor.apply(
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
                            let ledger = ws.ledger();
                            let newest = ledger.events().iter().enumerate().rev().find_map(
                                |(at, event)| match &event.kind {
                                    LogKind::Failed {
                                        failure,
                                        unit: ev_unit,
                                        ..
                                    } if (*ev_unit == unit
                                        || ev_unit.chapter() == Some(id))
                                        && !ledger.redone(at, ev_unit, failure.blame) =>
                                    {
                                        Some(failure.blame)
                                    }
                                    _ => None,
                                },
                            );
                            match newest {
                                Some(step) => step,
                                None => bail!("chapter {chapter} has nothing to retry"),
                            }
                        }
                    };
                conductor.apply(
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
                conductor.apply(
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
