//! The conductor: the one place ops are applied, with the functions loaded (spec §15).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};

use crate::chain::Chain;
use crate::ledger::LogKind;
use crate::ops::{self, Mode, Op, OpClass, OpResult};
use crate::runner::schedule;
use crate::script::Point;
use crate::steps::StepId;

/// Applies ops to the workspaces under a root, with the script library under
/// a folder (`<root>/library` by default).
#[derive(Debug, Clone)]
pub struct Conductor {
    root: PathBuf,
    library: PathBuf,
    origins: PathBuf,
    listen: Option<crate::fleet::Listen>,
    timing: crate::fleet::Timing,
}

impl Conductor {
    pub fn new(root: &Path, library: &Path) -> Conductor {
        Conductor {
            root: root.to_path_buf(),
            library: library.to_path_buf(),
            origins: root.join("origins"),
            listen: None,
            timing: crate::fleet::Timing::default(),
        }
    }

    /// The folder that holds model origins (`<root>/origins` by default).
    pub fn origins(mut self, origins: &Path) -> Conductor {
        self.origins = origins.to_path_buf();
        self
    }

    /// Makes a run listen for workers.
    pub fn listen(mut self, listen: crate::fleet::Listen) -> Conductor {
        self.listen = Some(listen);
        self
    }

    /// The times a run keeps with its workers.
    pub fn timing(mut self, timing: crate::fleet::Timing) -> Conductor {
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
                stale,
            } => self.run(
                op,
                workspace,
                first.as_deref(),
                last.as_deref(),
                *until,
                *mode,
                *stale,
            ),
            Op::Read {
                query, workspace, ..
            } if query == "functions" => {
                let (_, chain) =
                    schedule::open_in(&self.root, &self.library, &self.origins, workspace)?;
                Ok(reading("functions", functions(&chain)))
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
                let (_, loaded) =
                    schedule::open_in(&self.root, &self.library, &self.origins, workspace)?;
                Ok(reading("chain", chain(&loaded, &point)))
            }
            Op::Read {
                query,
                workspace,
                args,
                ..
            } if query == "script_chain" => {
                let text = args
                    .get("point")
                    .and_then(Value::as_str)
                    .context("chain needs args.point")?;
                let point = Point::parse(text).map_err(anyhow::Error::msg)?;
                let ws = crate::workspace::Workspace::open(&self.root, workspace)?;
                let crawler = ws
                    .settings()
                    .get("crawl.crawler")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let recipe = ws.settings().get("scripts").cloned().unwrap_or(Value::Null);
                let bindings = ws
                    .settings()
                    .get("bindings")
                    .cloned()
                    .unwrap_or(Value::Null);
                let chain = Chain::resolve_in(
                    &crate::library::Library::open(&self.library),
                    &self.origins,
                    ws.dir(),
                    Some(crawler),
                    &recipe,
                    &bindings,
                )?;
                Ok(reading("script_chain", script_chain(&chain, &point)))
            }
            other => ops::apply_in(&self.root, &self.library, &self.origins, other, dry_run),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        op: &Op,
        name: &str,
        first: Option<&str>,
        last: Option<&str>,
        until: StepId,
        mode: Mode,
        stale: bool,
    ) -> Result<OpResult> {
        let (mut ws, chain) = schedule::open_in(&self.root, &self.library, &self.origins, name)?;
        let plan = schedule::plan(&ws, &chain, first, last, until)?;
        if mode == Mode::Plan {
            return Ok(OpResult {
                class: OpClass::Run,
                dry_run: true,
                summary: schedule::summary(&plan, None),
                stale: Vec::new(),
                output: schedule::output(&plan, None),
            });
        }
        let report =
            crate::fleet::go(&mut ws, &chain, &plan, self.listen.as_ref(), &self.timing, stale)?;
        // What the run left, not what it found.
        let after = schedule::plan(&ws, &chain, first, last, until)?;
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

/// Every script the workspace can reach, and the packages it comes from.
fn functions(chain: &Chain) -> Value {
    json!({
        "packages": chain.packages().iter().map(|source| json!({
            "name": source.name,
            "version": source.version,
        })).collect::<Vec<_>>(),
        "scripts": chain.scripts().iter().map(|script| json!({
            "id": script.id,
            "step": script.step,
            "hooks": script.hooks.iter().map(|hook| hook.name()).collect::<Vec<_>>(),
            "scope": script.scope,
        })).collect::<Vec<_>>(),
    })
}

/// The new script chain at a point, in the order it runs.
fn script_chain(chain: &Chain, point: &Point) -> Value {
    json!({
        "point": point.to_string(),
        "chain": chain.chain(point).iter().map(|entry| {
            let script = &entry.script;
            json!({
                "id": script.id,
                "order": entry.order,
                "package": script.package,
                "version": script.version,
                "scope": script.scope,
                "params": script.params,
                "summary": script.summary,
                "tags": script.tags,
            })
        }).collect::<Vec<_>>(),
    })
}

/// The functions attached at a point, in the order they run.
fn chain(chain: &Chain, point: &Point) -> Value {
    json!({
        "point": point.to_string(),
        "chain": chain.chain_at(point.step, point.hook).iter().map(|function| json!({
            "id": function.id,
            "scope": function.scope,
            "params": function.params,
        })).collect::<Vec<_>>(),
    })
}
