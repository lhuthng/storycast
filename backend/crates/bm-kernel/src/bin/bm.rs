//! `bm`: the command line of the remade pipeline.

use anyhow::Result;
use bm_kernel::{Inductor, Op, OpClass, OpResult, Target, Workspace};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::path::PathBuf;

/// The storycast pipeline: one command runs it, the rest looks or steps in.
#[derive(Parser)]
#[command(name = "bm")]
struct Cli {
    /// The directory that holds `workspaces/`.
    #[arg(long, global = true, default_value = ".")]
    root: PathBuf,
    /// The directory that holds the origins: `core/`, `crawlers/`, `adapters/`, `packs/`, `engines/`.
    #[arg(long, global = true, default_value = "origins")]
    origins: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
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
    },
    /// Show an artifact of a chapter, by the chapter's id or its place in the book.
    Show {
        name: String,
        chapter: String,
        contract: String,
    },
    /// The functions a workspace can reach.
    Fn {
        #[command(subcommand)]
        command: Fn,
    },
}

#[derive(Subcommand)]
enum Ws {
    /// Make a workspace.
    New { name: String },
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
enum Fn {
    /// Every function the book's workspace can reach, and the origins they come from.
    Ls { name: String },
    /// What is attached at a point of that workspace, in the order it runs.
    Chain { name: String, point: String },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = cli.root;
    let origins = cli.origins;
    let inductor = Inductor::new(&root, &origins);
    let result = match cli.command {
        Command::Ws {
            command: Ws::New { name },
        } => {
            Workspace::create(&root, &name)?;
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
        Command::Show {
            name,
            chapter,
            contract,
        } => inductor.apply(
            &Op::Read {
                workspace: name,
                query: "show".to_owned(),
                args: json!({ "chapter": chapter, "contract": contract }),
            },
            false,
        )?,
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
        Command::Run {
            name,
            first,
            last,
            until,
            plan,
        } => {
            let book = Workspace::open(&root, &name)?;
            let chapter = |text: Option<String>| -> Result<_> {
                match text {
                    Some(text) => book.chapter(&text).map(Some),
                    None => Ok(None),
                }
            };
            inductor.apply(
                &Op::Run {
                    workspace: name,
                    first: chapter(first)?,
                    last: chapter(last)?,
                    until,
                    mode: if plan {
                        bm_kernel::Mode::Plan
                    } else {
                        bm_kernel::Mode::Go
                    },
                },
                false,
            )?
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
