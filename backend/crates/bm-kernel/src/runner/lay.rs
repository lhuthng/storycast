//! What a step reads on a unit, and the key it writes under: one laying for
//! the runner, the plan and the packet (spec §4, §9).

use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::book::{Book, Node, NodeId};
use crate::contracts::version;
use crate::decl::{decl, KernelOp, Live};
use crate::functions::{Function, Pool};
use crate::ids::{ChapterId, Unit};
use crate::keys::{artifact_key, sha256, Hash32, Key, KeyBuilder};
use crate::steps::StepId;
use crate::workspace::Workspace;

/// The step's action: a kernel op, or the program a function ships.
pub(crate) enum Act {
    Op(KernelOp),
    Program(Rc<Function>),
}

/// A step laid on a unit: what it runs, what it reads and what it writes.
pub(crate) struct Laid {
    pub writes: &'static str,
    pub act: Act,
    /// The one contract it reads, when it reads only that.
    pub contract: Option<&'static str>,
    /// The keys of what it reads, in the order of the step's row.
    pub inputs: Vec<Key>,
    /// `ctx.input`: the artifact itself when it reads one thing, else a field per read.
    pub input: Value,
    /// `ctx.artifacts`: the contracts it reads, by name.
    pub artifacts: Value,
    pub key: Key,
    pub implementation: Hash32,
}

/// How a step stands on a unit.
pub(crate) enum Laying {
    Ready(Laid),
    /// What it reads is not in the store.
    Waiting,
    /// This build cannot run it.
    Unavailable,
}

/// Lays `step` on `unit`: whether it can run here, whether what it reads is
/// there, and the key it writes under.
pub(crate) fn lay(ws: &Workspace, pool: &Pool, unit: &Unit, step: StepId) -> Result<Laying> {
    let row = decl(step);
    let Some(writes) = row.writes else {
        return Ok(Laying::Unavailable);
    };
    let act = match row.op {
        Some(op) => Act::Op(op),
        None => match pool.program(step) {
            Some(function) => Act::Program(function.clone()),
            None => return Ok(Laying::Unavailable),
        },
    };
    let mut fields = Map::new();
    let mut artifacts = Map::new();
    let mut keys = Vec::new();
    for read in row.reads {
        let Some(record) = ws.ledger().current(read, unit) else {
            return Ok(Laying::Waiting);
        };
        let value: Value = ws.store().get_json(&record.hash)?;
        keys.push(record.key);
        artifacts.insert((*read).to_owned(), value.clone());
        fields.insert((*read).to_owned(), value);
    }
    if row.live != Live::Nothing {
        // The settings are what the step runs on, so they are an input.
        let crawl = ws
            .settings()
            .get("crawl")
            .cloned()
            .unwrap_or_else(|| json!({}));
        keys.push(Key::from(sha256(&serde_json::to_vec(&crawl)?)));
        fields.insert("crawl".to_owned(), crawl);
        if row.live == Live::CrawlAndChapter {
            let Unit::Chapter { id } = *unit else {
                bail!("{step} runs on a chapter")
            };
            let Some(node) = chapter(ws, id)? else {
                return Ok(Laying::Waiting);
            };
            keys.push(
                KeyBuilder::new()
                    .text("chapter")
                    .text(&id.to_string())
                    .finish(),
            );
            fields.insert("chapter".to_owned(), node);
        }
    }
    let contract = if row.reads.len() == 1 && row.live == Live::Nothing {
        Some(row.reads[0])
    } else {
        None
    };
    let input = match (contract, fields.len()) {
        (Some(_), 1) => fields.into_values().next().expect("one field"),
        _ => Value::Object(fields),
    };
    let implementation = pool.implementation(step, row.version);
    let key = artifact_key(
        writes,
        version(writes).map_err(anyhow::Error::msg)?[0],
        &keys,
        implementation,
        None,
    );
    Ok(Laying::Ready(Laid {
        writes,
        act,
        contract,
        inputs: keys,
        input,
        artifacts: Value::Object(artifacts),
        key,
        implementation,
    }))
}

/// The chapter's node in the Book, as `ctx.input.chapter`.
fn chapter(ws: &Workspace, id: ChapterId) -> Result<Option<Value>> {
    let book: Book = ws.tree()?;
    let mut found: Option<Value> = None;
    fn walk(nodes: &[Node], id: ChapterId, found: &mut Option<Value>) {
        for node in nodes {
            if node.id == (NodeId::Chapter { id }) {
                *found = Some(json!({
                    "id": id.to_string(),
                    "kind": node.kind,
                    "ordinal": node.ordinal,
                    "title": node.title,
                    "url": node.url,
                    "chapter": node.chapter,
                }));
                return;
            }
            walk(&node.children, id, found);
            if found.is_some() {
                return;
            }
        }
    }
    walk(&book.tree, id, &mut found);
    Ok(found)
}

#[cfg(test)]
mod tests;
