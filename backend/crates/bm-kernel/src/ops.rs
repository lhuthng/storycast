//! The ops: the only way to change a workspace (spec §15).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

use crate::book::Book;
use crate::contracts::{Cast, Contract};
use crate::ids::{ChapterId, Unit};
use crate::ledger::{at_or_after, LogKind};
use crate::steps::StepId;
use crate::workspace::Workspace;

/// The four classes. A class fixes what an op may do and what it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpClass {
    Read,
    Edit,
    Redo,
    Run,
}

/// What an edit changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Settings,
    Bible,
    Cast,
    Secrets,
    Bindings,
    Book,
}

/// Whether `run` only plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Plan,
    Go,
}

/// One thing to do to a workspace. Commands are names that fill one of these shapes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Edit {
        workspace: String,
        target: Target,
        action: String,
        payload: Value,
    },
    Redo {
        workspace: String,
        from: StepId,
        units: Vec<Unit>,
    },
    Run {
        workspace: String,
        /// The first chapter of the range; `None` is the book's first.
        first: Option<ChapterId>,
        /// The last chapter of the range; `None` is the book's last.
        last: Option<ChapterId>,
        until: StepId,
        mode: Mode,
    },
    Stop {
        workspace: String,
    },
    Read {
        workspace: String,
        query: String,
        args: Value,
    },
}

impl Op {
    /// The name of the workspace the op is for.
    pub fn workspace(&self) -> &str {
        match self {
            Op::Edit { workspace, .. }
            | Op::Redo { workspace, .. }
            | Op::Run { workspace, .. }
            | Op::Stop { workspace }
            | Op::Read { workspace, .. } => workspace,
        }
    }
}

/// What an op did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpResult {
    pub class: OpClass,
    pub dry_run: bool,
    pub summary: String,
    /// What became stale, as `unit at step`.
    pub stale: Vec<String>,
    pub output: Value,
}

/// Runs one op on the workspace it names, under `root/workspaces/`. A dry run
/// computes the result and writes nothing.
pub fn apply(root: &Path, op: &Op, dry_run: bool) -> Result<OpResult> {
    let mut ws = Workspace::open(root, op.workspace())?;
    match op {
        Op::Edit {
            target: Target::Settings,
            action,
            payload,
            ..
        } if action == "set" => {
            let path = payload
                .get("path")
                .and_then(Value::as_str)
                .context("settings set needs payload.path")?
                .to_owned();
            let value = payload
                .get("value")
                .cloned()
                .context("settings set needs payload.value")?;
            let mut settings = ws.settings().clone();
            let changed = settings.set(&path, value)?;
            let summary = if changed {
                format!("set {path}")
            } else {
                format!("{path} already had that value")
            };
            if changed && !dry_run {
                ws.set_settings(settings)?;
                ws.ledger_mut().append(LogKind::Op {
                    class: OpClass::Edit,
                    op: op.clone(),
                    result: json!({ "changed": true }),
                })?;
            }
            Ok(OpResult {
                class: OpClass::Edit,
                dry_run,
                summary,
                stale: Vec::new(),
                output: json!({ "path": path, "changed": changed }),
            })
        }
        Op::Redo { from, units, .. } => redo(&mut ws, op, *from, units, dry_run),
        Op::Read { query, args, .. } => read(&ws, query, args),
        Op::Edit { target, action, .. } => bail!("not built yet: edit {target:?} {action}"),
        Op::Stop { .. } => bail!("not built yet: stop"),
        Op::Run { .. } => bail!("a run loads the functions first: apply it through the inductor"),
    }
}

/// Forgets what `from` wrote for `units`, and everything after it. A dry run
/// says what would become stale and writes nothing; a redo with nothing to
/// forget writes nothing either (spec §15).
fn redo(
    ws: &mut Workspace,
    op: &Op,
    from: StepId,
    units: &[Unit],
    dry_run: bool,
) -> Result<OpResult> {
    let mut stale: Vec<String> = Vec::new();
    for (at, event) in ws.ledger().events().iter().enumerate() {
        let (unit, step) = match &event.kind {
            LogKind::Artifact { record } => (record.unit, record.step),
            // A step can fail before it writes any artifact (a broken hook,
            // a config error); the redo must still clear that failure.
            LogKind::Failed { failure, unit, .. } => (*unit, Some(failure.blame)),
            _ => continue,
        };
        let Some(step) = step else {
            continue;
        };
        if !units.contains(&unit) || !at_or_after(step, from) || ws.ledger().redone(at, &unit, step)
        {
            continue;
        }
        let line = format!("{unit} at {step}");
        if !stale.contains(&line) {
            stale.push(line);
        }
    }
    if stale.is_empty() {
        return Ok(OpResult {
            class: OpClass::Redo,
            dry_run,
            summary: format!("nothing to redo from {from}"),
            stale: Vec::new(),
            output: json!({ "stale": Vec::<String>::new() }),
        });
    }
    let n = if stale.len() == 1 {
        "1 record".to_owned()
    } else {
        format!("{} records", stale.len())
    };
    let summary = if dry_run {
        format!("would forget {n}")
    } else {
        format!("forgot {n}")
    };
    let output = json!({ "stale": stale.clone() });
    if !dry_run {
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Redo,
            op: op.clone(),
            result: json!({ "stale": stale.clone() }),
        })?;
    }
    Ok(OpResult {
        class: OpClass::Redo,
        dry_run,
        summary,
        stale,
        output,
    })
}

fn read(ws: &Workspace, query: &str, args: &Value) -> Result<OpResult> {
    let output = match query {
        "status" => {
            let book: Book = ws
                .get(&Unit::Book, None)?
                .context("the workspace has no Book")?;
            let mut artifacts = Vec::new();
            for contract in [Book::NAME, Cast::NAME] {
                if let Some(record) = ws.ledger().latest(contract, &Unit::Book, None) {
                    artifacts.push(json!({
                        "contract": record.contract,
                        "version": record.version,
                        "key": record.key,
                        "hash": record.hash,
                    }));
                }
            }
            json!({
                "name": ws.name(),
                "title": book.title,
                "chapters": book.chapters().len(),
                "artifacts": artifacts,
            })
        }
        "settings" => match args.get("path").and_then(Value::as_str) {
            Some(path) => ws
                .settings()
                .get(path)
                .cloned()
                .with_context(|| format!("no setting at {path}"))?,
            None => ws.settings().to_json(),
        },
        "book" => serde_json::to_value(
            ws.get::<Book>(&Unit::Book, None)?
                .context("the workspace has no Book")?,
        )?,
        "cast" => serde_json::to_value(
            ws.get::<Cast>(&Unit::Book, None)?
                .context("the workspace has no Cast")?,
        )?,
        "show" => {
            let chapter = args
                .get("chapter")
                .and_then(Value::as_str)
                .context("show needs args.chapter")?;
            let contract = args
                .get("contract")
                .and_then(Value::as_str)
                .context("show needs args.contract")?;
            let record = ws
                .ledger()
                .current(
                    contract,
                    &Unit::Chapter {
                        id: ws.chapter(chapter)?,
                    },
                )
                .with_context(|| format!("no {contract} for chapter {chapter}"))?;
            ws.store().get_json(&record.hash)?
        }
        other => bail!("unknown read: {other}"),
    };
    Ok(OpResult {
        class: OpClass::Read,
        dry_run: false,
        summary: query.to_owned(),
        stale: Vec::new(),
        output,
    })
}

#[cfg(test)]
mod tests;
