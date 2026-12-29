//! The ops: the only way to change a workspace (spec §15).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

use crate::bible::Bible;
use crate::book::Book;
use crate::contracts::{Cast, CastEntry, Contract};
use crate::decl::decl;
use crate::ids::{EntityId, PartId, TakeId, Unit};
use crate::ledger::{covers, redo_affects, LogKind};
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
        /// The first chapter of the range: its id, or its 1-based place in the book.
        first: Option<String>,
        /// The last chapter of the range, named the same way.
        last: Option<String>,
        until: StepId,
        mode: Mode,
        /// Run stale crawl and digest jobs too, not only missing ones.
        #[serde(default)]
        stale: bool,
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
    apply_in(
        root,
        &root.join("library"),
        &root.join("origins"),
        op,
        dry_run,
    )
}

/// Runs one op with the script library at `library` and model origins at
/// `origins`.
pub(crate) fn apply_in(
    root: &Path,
    library: &Path,
    origins: &Path,
    op: &Op,
    dry_run: bool,
) -> Result<OpResult> {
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
            if path == "models" || path.starts_with("models.") {
                let ids = ws.root().ok().map(|root| {
                    crate::provider::registry::load_providers(root)
                        .map(|providers| providers.into_keys().collect::<std::collections::BTreeSet<_>>())
                });
                let provider_ids = match ids {
                    Some(result) => Some(result?),
                    None => None,
                };
                crate::models::validate(&settings, provider_ids.as_ref())
                    .map_err(anyhow::Error::msg)?;
            }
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
        Op::Redo { from, units, .. } => {
            let result = redo(&mut ws, op, *from, units, dry_run)?;
            if !dry_run {
                crate::bible::rebuild(&mut ws)?;
            }
            Ok(result)
        }
        Op::Read { query, args, .. } => read(&ws, query, args),
        Op::Edit {
            target: Target::Cast,
            action,
            payload,
            ..
        } => cast_edit(
            &mut ws,
            op,
            action,
            payload,
            dry_run,
            (root, library, origins),
        ),
        Op::Edit {
            target: Target::Settings,
            action,
            payload,
            ..
        } if action == "take_reroll" => take_reroll(&mut ws, op, payload, dry_run),
        Op::Edit {
            target: Target::Settings,
            action,
            payload,
            ..
        } if action == "take_pin" => take_pin(&mut ws, op, payload, dry_run),
        Op::Edit { target, action, .. } => bail!("not built yet: edit {target:?} {action}"),
        Op::Stop { .. } => bail!("not built yet: stop"),
        Op::Run { .. } => bail!("a run loads the functions first: apply it through the conductor"),
    }
}

fn stale_for(ws: &Workspace, from: StepId, units: &[Unit]) -> Vec<String> {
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
        if !covers(units, &unit) || !redo_affects(from, step) || ws.ledger().redone(at, &unit, step)
        {
            continue;
        }
        let line = format!("{unit} at {step}");
        if !stale.contains(&line) {
            stale.push(line);
        }
    }
    stale
}

/// Redoes `units` from `from` now, returning how many records became stale.
pub(crate) fn redo_now(ws: &mut Workspace, from: StepId, units: &[Unit]) -> Result<usize> {
    let stale = stale_for(ws, from, units);
    let cleared = stale.len();
    if cleared > 0 {
        let op = Op::Redo {
            workspace: ws.name().to_owned(),
            from,
            units: units.to_vec(),
        };
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Redo,
            op,
            result: json!({ "stale": stale }),
        })?;
    }
    Ok(cleared)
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
    let stale = stale_for(ws, from, units);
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

fn current_cast(ws: &Workspace) -> Result<Option<Cast>> {
    match ws.ledger().current("Cast", &Unit::Book) {
        Some(record) => Ok(Some(ws.store().get_json(&record.hash)?)),
        None => Ok(None),
    }
}

fn cast_edit(
    ws: &mut Workspace,
    op: &Op,
    action: &str,
    payload: &Value,
    dry_run: bool,
    dirs: (&Path, &Path, &Path),
) -> Result<OpResult> {
    let (root, library, origins) = dirs;
    let (_, chain) = crate::runner::schedule::open_in(root, library, origins, ws.name())?;
    let engine = chain
        .engine()
        .context("cast edits need an engine in the workspace")?;
    cast_edit_with(ws, op, action, payload, dry_run, engine)
}

/// Applies a cast edit with the engine it names.
pub(crate) fn cast_edit_with(
    ws: &mut Workspace,
    op: &Op,
    action: &str,
    payload: &Value,
    dry_run: bool,
    engine: &crate::engine::Engine,
) -> Result<OpResult> {
    let target = ws
        .settings()
        .get("language.target")
        .and_then(Value::as_str)
        .unwrap_or("");
    let old = current_cast(ws)?.unwrap_or_else(Cast::empty);
    let old_version = old.version;
    let mut entries = old.entries.clone();
    let mut slots = old.slots.clone();
    let check_voice = |voice: &str| -> Result<()> {
        let found = engine
            .voice(voice)
            .with_context(|| format!("no voice {voice:?} in the engine's registry"))?;
        if !crate::engine::speaks(found, target) {
            bail!("voice {voice:?} does not speak the target language {target:?}");
        }
        Ok(())
    };
    match action {
        "set" | "pin" => {
            let entity: EntityId = payload
                .get("entity")
                .and_then(Value::as_str)
                .context("cast set needs payload.entity")
                .and_then(|text| text.parse().map_err(anyhow::Error::msg))?;
            let given = payload.get("voice").and_then(Value::as_str);
            let existing = entries.iter().find(|entry| entry.entity == entity);
            let voice = match (given, existing) {
                (Some(voice), _) => voice.to_owned(),
                (None, Some(entry)) => entry.voice.clone(),
                (None, None) => bail!("cast pin needs payload.voice for a new entry"),
            };
            check_voice(&voice)?;
            if let Some(entry) = entries.iter_mut().find(|entry| entry.entity == entity) {
                entry.voice = voice;
                entry.pinned = true;
            } else {
                entries.push(CastEntry {
                    entity,
                    voice,
                    pinned: true,
                });
            }
        }
        "recast" => {
            let entity: Option<EntityId> = match payload.get("entity").and_then(Value::as_str) {
                Some(text) => Some(text.parse().map_err(anyhow::Error::msg)?),
                None => None,
            };
            match entity {
                Some(entity) => entries.retain(|entry| entry.entity != entity || entry.pinned),
                None => {
                    entries.retain(|entry| entry.pinned);
                    slots.clear();
                }
            }
        }
        other => bail!("unknown cast edit {other}"),
    }
    let changed = old.engine != engine.name || entries != old.entries || slots != old.slots;
    let cast = Cast {
        version: if changed {
            old_version.saturating_add(1)
        } else {
            old_version
        },
        engine: engine.name.clone(),
        entries,
        slots,
    };
    if changed && !dry_run {
        ws.put::<Cast>(&Unit::Book, &cast)?;
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Edit,
            op: op.clone(),
            result: json!({ "changed": true, "version": cast.version }),
        })?;
    }
    let summary = if changed {
        format!("cast {action}: version {}", cast.version)
    } else {
        format!("cast {action}: unchanged")
    };
    Ok(OpResult {
        class: OpClass::Edit,
        dry_run,
        summary,
        stale: Vec::new(),
        output: json!({ "changed": changed, "version": cast.version }),
    })
}

fn take_line(ws: &Workspace, payload: &Value) -> Result<(String, TakeId)> {
    let chapter = payload
        .get("chapter")
        .and_then(Value::as_str)
        .context("the take needs payload.chapter")?;
    let id = ws.chapter(chapter)?;
    let line = match payload.get("line") {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(text)) => text.clone(),
        _ => bail!("the take needs payload.line"),
    };
    if line == "#title" {
        return Ok((format!("{chapter}:#title"), TakeId::Title { chapter: id }));
    }
    let n: u32 = line.parse().context("the line is a number or #title")?;
    if n == 0 {
        bail!("a line number starts at 1");
    }
    Ok((
        format!("{chapter}:{n}"),
        TakeId::Line {
            chapter: id,
            line: crate::ids::LineId { chapter: id, n },
        },
    ))
}

fn take_pin(ws: &mut Workspace, op: &Op, payload: &Value, dry_run: bool) -> Result<OpResult> {
    let (key, _) = take_line(ws, payload)?;
    let hash = payload
        .get("take")
        .and_then(Value::as_str)
        .context("take pin needs payload.take")?
        .to_owned();
    let mut settings = ws.settings().clone();
    let path = format!("takes.pinned.{key}");
    let changed = settings.set(&path, Value::String(hash.clone()))?;
    if changed && !dry_run {
        ws.set_settings(settings)?;
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Edit,
            op: op.clone(),
            result: json!({ "pinned": { "take": key, "hash": hash } }),
        })?;
    }
    Ok(OpResult {
        class: OpClass::Edit,
        dry_run,
        summary: if changed {
            format!("pinned take {key} to {hash}")
        } else {
            format!("take {key} was already pinned to {hash}")
        },
        stale: Vec::new(),
        output: json!({ "pinned": { "take": key, "hash": hash }, "changed": changed }),
    })
}

fn take_reroll(ws: &mut Workspace, op: &Op, payload: &Value, dry_run: bool) -> Result<OpResult> {
    let (key, id) = take_line(ws, payload)?;
    let TakeId::Line { .. } = id else {
        bail!("the title take has no reroll salt");
    };
    let mut settings = ws.settings().clone();
    let current = settings
        .get("takes.salts")
        .and_then(Value::as_object)
        .and_then(|salts| salts.get(&key))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let next = current.saturating_add(1);
    settings.set(&format!("takes.salts.{key}"), json!(next))?;
    if !dry_run {
        ws.set_settings(settings)?;
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Edit,
            op: op.clone(),
            result: json!({ "salt": { "take": key, "value": next } }),
        })?;
    }
    let unit = Unit::Take { id };
    let pin = ws
        .settings()
        .get("takes.pinned")
        .and_then(Value::as_object)
        .and_then(|pinned| pinned.get(&key))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let current_hash = ws
        .ledger()
        .latest("Take", &unit, Some(StepId::RenderSpeak))
        .map(|record| record.hash.to_string());
    if pin.is_some() && pin == current_hash {
        return Ok(OpResult {
            class: OpClass::Redo,
            dry_run,
            summary: format!("take {key} is pinned to its current take; kept it"),
            stale: Vec::new(),
            output: json!({ "salt": next, "pinned": true, "stale": [] }),
        });
    }
    let redo_op = Op::Redo {
        workspace: ws.name().to_owned(),
        from: StepId::RenderSpeak,
        units: vec![unit],
    };
    let result = redo(ws, &redo_op, StepId::RenderSpeak, &[unit], dry_run)?;
    Ok(OpResult {
        class: OpClass::Redo,
        dry_run,
        summary: format!("salt {next}; {}", result.summary),
        stale: result.stale.clone(),
        output: json!({ "salt": next, "stale": result.stale }),
    })
}

fn read(ws: &Workspace, query: &str, args: &Value) -> Result<OpResult> {
    let output = match query {
        "status" => {
            let book: Book = ws.tree()?;
            let mut artifacts = Vec::new();
            for contract in [Book::NAME, Bible::NAME, Cast::NAME] {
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
        "book" => serde_json::to_value(ws.tree()?)?,
        "bible" => {
            let book: Book = ws.tree()?;
            let bible = crate::bible::current(ws)?;
            let at = match args.get("at").and_then(Value::as_str) {
                Some(text) => Some(ws.chapter(text)?),
                None => None,
            };
            serde_json::to_value(bible.as_of(&book, at))?
        }
        "cast" => serde_json::to_value(current_cast(ws)?.context("the workspace has no Cast")?)?,
        "show" => {
            let chapter = args
                .get("chapter")
                .and_then(Value::as_str)
                .context("show needs args.chapter")?;
            let contract = args
                .get("contract")
                .and_then(Value::as_str)
                .context("show needs args.contract")?;
            let id = ws.chapter(chapter)?;
            let part_contract = matches!(
                contract,
                "PreparedPart" | "Judgment" | "Attribution" | "StagedPart"
            );
            let record = if contract == "SoundTake" {
                // The command line's positional number arrives as `part`.
                let cue = args
                    .get("cue")
                    .or_else(|| args.get("part"))
                    .and_then(Value::as_u64)
                    .unwrap_or(1) as u32;
                if cue == 0 {
                    bail!("show expects a cue position from 1");
                }
                ws.ledger()
                    .current(contract, &crate::sounds::take_unit(id, cue))
                    .with_context(|| format!("no {contract} for chapter {chapter} cue {cue}"))?
            } else if matches!(contract, "Take" | "TakeSpec") {
                let line = match args.get("line").or_else(|| args.get("part")) {
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(text)) => text.clone(),
                    _ => "1".to_owned(),
                };
                let take = if line == "#title" {
                    TakeId::Title { chapter: id }
                } else {
                    let n: u32 = line.parse().context("the line is a number or #title")?;
                    if n == 0 {
                        bail!("show expects a line number from 1");
                    }
                    TakeId::Line {
                        chapter: id,
                        line: crate::ids::LineId { chapter: id, n },
                    }
                };
                ws.ledger()
                    .current(contract, &Unit::Take { id: take })
                    .with_context(|| format!("no {contract} for chapter {chapter} line {line}"))?
            } else if part_contract {
                let part = args.get("part").and_then(Value::as_u64).unwrap_or(1) as u16;
                ws.ledger()
                    .current(
                        contract,
                        &Unit::Part {
                            id: PartId {
                                chapter: id,
                                index: part,
                            },
                        },
                    )
                    .with_context(|| format!("no {contract} for chapter {chapter} part {part}"))?
            } else {
                ws.ledger()
                    .current(contract, &Unit::Chapter { id })
                    .with_context(|| format!("no {contract} for chapter {chapter}"))?
            };
            ws.store().get_json(&record.hash)?
        }
        "prompt" => {
            let chapter = args
                .get("chapter")
                .and_then(Value::as_str)
                .context("show prompt needs args.chapter")?;
            let step = args
                .get("step")
                .and_then(Value::as_str)
                .context("show prompt needs args.step")?;
            let step = step.parse::<StepId>().map_err(anyhow::Error::msg)?;
            let part = args.get("part").and_then(Value::as_u64).unwrap_or(1) as u16;
            let row = decl(step);
            let id = ws.chapter(chapter)?;
            let unit = if row.part_job {
                Unit::Part {
                    id: PartId {
                        chapter: id,
                        index: part,
                    },
                }
            } else {
                Unit::Chapter { id }
            };
            let one_call = row.all_parts || row.part_job;
            let call = ws
                .ledger()
                .events()
                .iter()
                .rev()
                .find_map(|event| match &event.kind {
                    LogKind::Call {
                        unit: at,
                        step: at_step,
                        part: at_part,
                        call,
                        ..
                    } if *at == unit && *at_step == step && (one_call || *at_part == part) => {
                        Some(*call)
                    }
                    _ => None,
                })
                .with_context(|| {
                    if row.part_job {
                        format!("no call of {step} on chapter {chapter} part {part}")
                    } else if one_call {
                        format!("no call of {step} on chapter {chapter}")
                    } else {
                        format!("no call of {step} on chapter {chapter} part {part}")
                    }
                })?;
            ws.store().get_json(&call)?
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
