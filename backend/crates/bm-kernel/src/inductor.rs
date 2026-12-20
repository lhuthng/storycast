//! The inductor: the one place ops are applied, with the functions loaded (spec §15).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};

use crate::functions::{Point, Pool};
use crate::ledger::LogKind;
use crate::ops::{self, Mode, Op, OpClass, OpResult};
use crate::runner::schedule;
use crate::steps::{hooks, StepId};

/// Applies ops to the workspaces under a root, with the origins under a folder.
#[derive(Debug, Clone)]
pub struct Inductor {
    root: PathBuf,
    origins: PathBuf,
    listen: Option<crate::fleet::Listen>,
    timing: crate::fleet::Timing,
}

impl Inductor {
    pub fn new(root: &Path, origins: &Path) -> Inductor {
        Inductor {
            root: root.to_path_buf(),
            origins: origins.to_path_buf(),
            listen: None,
            timing: crate::fleet::Timing::default(),
        }
    }

    /// Makes a run listen for workers.
    pub fn listen(mut self, listen: crate::fleet::Listen) -> Inductor {
        self.listen = Some(listen);
        self
    }

    /// The times a run keeps with its workers.
    pub fn timing(mut self, timing: crate::fleet::Timing) -> Inductor {
        self.timing = timing;
        self
    }

    /// Applies one op. Reads, edits and redos are the ops' own; a run, and the
    /// reads about functions, need the functions loaded first.
    pub fn apply(&self, op: &Op, dry_run: bool) -> Result<OpResult> {
        match op {
            Op::Run {
                workspace,
                first,
                last,
                until,
                mode,
            } => self.run(
                op,
                workspace,
                first.as_deref(),
                last.as_deref(),
                *until,
                *mode,
            ),
            Op::Read {
                query, workspace, ..
            } if query == "functions" => {
                let (_, pool) = schedule::open(&self.root, &self.origins, workspace)?;
                Ok(reading("functions", functions(&pool)))
            }
            Op::Read {
                query,
                workspace,
                args,
                ..
            } if query == "chain" => {
                let text = args
                    .get("point")
                    .and_then(Value::as_str)
                    .context("chain needs args.point")?;
                let point = Point::parse(text).map_err(anyhow::Error::msg)?;
                let (_, pool) = schedule::open(&self.root, &self.origins, workspace)?;
                Ok(reading("chain", chain(&pool, &point)))
            }
            other => ops::apply(&self.root, other, dry_run),
        }
    }

    fn run(
        &self,
        op: &Op,
        name: &str,
        first: Option<&str>,
        last: Option<&str>,
        until: StepId,
        mode: Mode,
    ) -> Result<OpResult> {
        let (mut ws, pool) = schedule::open(&self.root, &self.origins, name)?;
        let plan = schedule::plan(&ws, &pool, first, last, until)?;
        if mode == Mode::Plan {
            return Ok(OpResult {
                class: OpClass::Run,
                dry_run: true,
                summary: schedule::summary(&plan, None),
                stale: Vec::new(),
                output: schedule::output(&plan, None),
            });
        }
        let report = crate::fleet::go(&mut ws, &pool, &plan, self.listen.as_ref(), &self.timing)?;
        // What the run left, not what it found.
        let after = schedule::plan(&ws, &pool, first, last, until)?;
        let output = schedule::output(&after, Some(&report));
        if report.stopped_by.is_some() {
            ws.ledger_mut().append(LogKind::Op {
                class: OpClass::Run,
                op: Op::Stop {
                    workspace: name.to_owned(),
                },
                result: json!({ "stopped": true }),
            })?;
        }
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Run,
            op: op.clone(),
            result: output.clone(),
        })?;
        Ok(OpResult {
            class: OpClass::Run,
            dry_run: false,
            summary: schedule::summary(&after, Some(&report)),
            stale: Vec::new(),
            output,
        })
    }
}

fn reading(query: &str, output: Value) -> OpResult {
    OpResult {
        class: OpClass::Read,
        dry_run: false,
        summary: query.to_owned(),
        stale: Vec::new(),
        output,
    }
}

/// Every function the workspace can reach, and the origins it comes from.
fn functions(pool: &Pool) -> Value {
    json!({
        "origins": pool.origins().iter().map(|origin| json!({
            "kind": origin.kind,
            "name": origin.name,
        })).collect::<Vec<_>>(),
        "functions": pool.functions().iter().map(|function| json!({
            "id": function.id,
            "step": function.step,
            "hooks": hooks(function.step).iter().filter(|hook| function.parts.has(**hook))
                .map(|hook| hook.name()).collect::<Vec<_>>(),
            "scope": function.scope,
        })).collect::<Vec<_>>(),
    })
}

/// The functions attached at a point, in the order they run.
fn chain(pool: &Pool, point: &Point) -> Value {
    json!({
        "point": point.to_string(),
        "chain": pool.chain(point.step, point.hook).iter().map(|function| json!({
            "id": function.id,
            "scope": function.scope,
            "params": function.params,
        })).collect::<Vec<_>>(),
    })
}
