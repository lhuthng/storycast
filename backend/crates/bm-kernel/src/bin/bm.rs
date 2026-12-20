//! `bm`: the command line of the remade pipeline.

use anyhow::Result;
use bm_kernel::{apply, Op, Target, Workspace};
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

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = cli.root;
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
        Command::Status { name } => apply(
            &root,
            &Op::Read {
                workspace: name,
                query: "status".to_owned(),
                args: json!({}),
            },
            false,
        )?,
        Command::Settings {
            command: Settings::Get { name, path },
        } => apply(
            &root,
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
        } => apply(
            &root,
            &Op::Edit {
                workspace: name,
                target: Target::Settings,
                action: "set".to_owned(),
                payload: json!({ "path": path, "value": parse_value(&value) }),
            },
            dry_run,
        )?,
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

/// JSON when it parses, and the text itself as a string otherwise.
fn parse_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::String(text.to_owned()))
}
