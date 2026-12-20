//! The loop that runs one step on one unit: `pre`, the action, `post`, the
//! gate and the store (spec §5, §8, §9).

mod clean;
pub(crate) mod schedule;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use mlua::Function as LuaFunction;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contracts::{fits, version, CrawlResult};
use crate::decl::{decl, KernelOp};
use crate::failure::{Action, Failure, FailureKind, Verdict};
use crate::functions::{Function, MapScope, Pool};
use crate::ids::Unit;
use crate::keys::{artifact_key, Hash32, Key};
use crate::ledger::{ArtifactRecord, LogKind, Status};
use crate::lua::{Context as Call, Fault, Said};
use crate::steps::{jumps, Hook, Scope, StepId};
use crate::workspace::Workspace;

/// How a step ended on a unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Next,
    Jump { to: StepId, scope: Scope },
    Fail(Failure),
}

/// One input of a step: the artifact it is.
struct Input {
    contract: &'static str,
    key: Key,
    value: Value,
}

/// What every hook of one attempt is told: the same for all of them.
struct Frame<'a> {
    step: StepId,
    unit: &'a Unit,
    attempt: u32,
    feedback: &'a [String],
    input: &'a Input,
    /// `ctx.artifacts`: the inputs, by contract.
    artifacts: Value,
    key: Key,
    writes: &'static str,
    implementation: Hash32,
}

/// How one attempt ended.
enum Tried {
    /// The step asks again, having learned `feedback`.
    Again(Option<String>),
    Done(Outcome),
}

type SaidBy = Rc<RefCell<Said>>;

/// One step run: the workspace, its functions, and what the functions may see.
pub struct Runner<'a> {
    ws: &'a mut Workspace,
    pool: &'a Pool,
    /// What `ctx.book` shows: the book and the cast.
    book: Value,
    /// What `ctx.log` said, for the run's log.
    logs: Vec<String>,
}

impl<'a> Runner<'a> {
    /// Opens what the functions may see beside their input.
    pub fn new(ws: &'a mut Workspace, pool: &'a Pool) -> Result<Runner<'a>> {
        let book = json!({
            "Book": stored(ws, "Book")?,
            "Cast": stored(ws, "Cast")?,
        });
        Ok(Runner {
            ws,
            pool,
            book,
            logs: Vec::new(),
        })
    }

    /// Takes what `ctx.log` said so far: the run's log.
    pub(crate) fn logs_out(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    /// Runs `step` on `unit`: `pre`, the action, `post`, the gate, the store.
    /// A retry loops in here until the step's asks are spent (spec §5).
    pub fn run(&mut self, step: StepId, unit: &Unit) -> Result<Outcome> {
        let row = decl(step);
        let (Some(writes), Some(op)) = (row.writes, row.op) else {
            bail!("{step} cannot run in this build")
        };
        let [read] = row.reads else {
            bail!("{step} reads several contracts, and this loop runs a step that reads one")
        };
        let read = *read;
        let input = self.input(read, unit)?;
        let implementation = self.pool.implementation(step, row.version);
        let key = artifact_key(
            writes,
            shape(writes)?[0],
            &[input.key],
            implementation,
            None,
        );
        // Publish once: the first accepted attempt is the artifact (spec §9).
        let published = self
            .ws
            .ledger()
            .latest(writes, unit, Some(step))
            .is_some_and(|record| record.key == key);
        if published {
            return Ok(Outcome::Next);
        }
        let budget = asks(self.ws.settings(), step);
        let spent = self.ws.ledger().attempts(writes, unit, step, &key);
        let mut feedback = Vec::new();
        for attempt in spent + 1..=budget {
            let frame = Frame {
                step,
                unit,
                attempt,
                feedback: &feedback,
                input: &input,
                artifacts: json!({ read: input.value }),
                key,
                writes,
                implementation,
            };
            match self.attempt(&frame, op)? {
                Tried::Again(learned) => feedback.extend(learned),
                Tried::Done(outcome) => return self.settle(unit, key, outcome),
            }
        }
        let failure = Failure::new(
            FailureKind::Permanent,
            "budget_spent",
            format!(
                "{budget} asks spent on {step}{}",
                self.complaint(unit, step)
                    .map_or_else(String::new, |last| format!("; the last verdict was {last}"))
            ),
            step,
            budget,
        );
        self.settle(unit, key, Outcome::Fail(failure))
    }

    /// One attempt: `pre`, the action, `post`, the gate, then the contract.
    fn attempt(&mut self, frame: &Frame<'_>, op: KernelOp) -> Result<Tried> {
        let said: SaidBy = Rc::new(RefCell::new(Said::default()));
        let mapped = match self.maps(frame, Hook::Pre, frame.input.value.clone(), &said) {
            Ok(mapped) => mapped,
            Err(failure) => return self.stopped(frame, &said, failure),
        };
        if let Err(why) = fits(frame.input.contract, &mapped) {
            let code = format!("contract.{}", frame.input.contract);
            self.refuse(frame, &code, &why, &mapped)?;
            return Ok(Tried::Again(None));
        }
        let raw = self.act(op, &mapped)?;
        let output = match self.maps(frame, Hook::Post, raw, &said) {
            Ok(output) => output,
            Err(failure) => return self.stopped(frame, &said, failure),
        };
        let mut warnings = Vec::new();
        let verdict = match self.gate(frame, &output, &said, &mut warnings) {
            Ok(verdict) => verdict,
            Err(failure) => return self.stopped(frame, &said, failure),
        };
        self.take_logs(frame, &said);
        warnings.extend(said.borrow().warnings.iter().cloned());
        match verdict.action {
            Action::Next => match fits(frame.writes, &output) {
                Ok(()) => {
                    self.keep(frame, Status::Accepted, &output, warnings)?;
                    Ok(Tried::Done(Outcome::Next))
                }
                Err(why) => {
                    let code = format!("contract.{}", frame.writes);
                    self.refuse(frame, &code, &why, &output)?;
                    Ok(Tried::Again(None))
                }
            },
            Action::Retry => {
                self.keep(frame, Status::Rejected, &output, warnings)?;
                Ok(Tried::Again(verdict.feedback))
            }
            Action::Jump => {
                // The gate let it past only for a jump the table holds.
                let jump = jumps(frame.step)
                    .iter()
                    .find(|jump| Some(jump.to) == verdict.to)
                    .expect("a jump the gate checked");
                self.keep(frame, Status::Rejected, &output, warnings)?;
                Ok(Tried::Done(Outcome::Jump {
                    to: jump.to,
                    scope: jump.scope,
                }))
            }
            Action::Exit => {
                self.keep(frame, Status::Rejected, &output, warnings)?;
                Ok(Tried::Done(Outcome::Fail(Failure::new(
                    FailureKind::Permanent,
                    verdict.code.unwrap_or_default(),
                    verdict.why.unwrap_or_default(),
                    frame.step,
                    frame.attempt,
                ))))
            }
        }
    }

    /// A function broke: what it said still reaches the log.
    fn stopped(&mut self, frame: &Frame<'_>, said: &SaidBy, failure: Failure) -> Result<Tried> {
        self.take_logs(frame, said);
        Ok(Tried::Done(Outcome::Fail(failure)))
    }

    fn take_logs(&mut self, frame: &Frame<'_>, said: &SaidBy) {
        self.logs.extend(
            said.borrow()
                .logs
                .iter()
                .map(|line| format!("{} {}: {line}", frame.unit, frame.step)),
        );
    }

    /// The functions at a map hook, in order. Each gets what the previous one
    /// returned; returning nothing passes it through (spec §3).
    fn maps(
        &mut self,
        frame: &Frame<'_>,
        hook: Hook,
        value: Value,
        said: &SaidBy,
    ) -> Result<Value, Failure> {
        let mut value = value;
        for function in self.pool.chain(frame.step, hook) {
            let mut args = vec![value.clone()];
            if hook == Hook::Post {
                args.push(frame.input.value.clone());
            }
            if let Some(back) = self.call(frame, hook, &function, args, said)? {
                value = back;
            }
        }
        Ok(value)
    }

    /// The functions at the gate: each sees the same output. The first `exit`
    /// ends the chain; otherwise the most severe verdict wins, and the other
    /// reasons stay as warnings (spec §3).
    fn gate(
        &mut self,
        frame: &Frame<'_>,
        output: &Value,
        said: &SaidBy,
        warnings: &mut Vec<Value>,
    ) -> Result<Verdict, Failure> {
        let mut worst: Option<Verdict> = None;
        for function in self.pool.chain(frame.step, Hook::Gate) {
            let back = self.call(frame, Hook::Gate, &function, vec![output.clone()], said)?;
            let verdict = match back {
                None => Verdict::next(),
                Some(value) => Verdict::parse(&value).map_err(|why| {
                    broke(
                        frame,
                        Hook::Gate,
                        Some(&function),
                        format!("its gate returned something that is not a verdict: {why}"),
                    )
                })?,
            };
            if verdict.action == Action::Jump
                && !jumps(frame.step)
                    .iter()
                    .any(|jump| Some(jump.to) == verdict.to)
            {
                return Err(broke(
                    frame,
                    Hook::Gate,
                    Some(&function),
                    format!(
                        "its gate jumps to {}, which the jump table does not hold for {}",
                        verdict.to.map_or("nothing".to_owned(), |to| to.to_string()),
                        frame.step
                    ),
                ));
            }
            self.ws
                .ledger_mut()
                .append(LogKind::Verdict {
                    unit: *frame.unit,
                    step: frame.step,
                    attempt: frame.attempt,
                    key: frame.key,
                    action: verdict.action,
                    code: verdict.code.clone(),
                    why: verdict.why.clone(),
                    by: Some(function.id.clone()),
                })
                .map_err(|e| broke(frame, Hook::Gate, Some(&function), e))?;
            if verdict.action == Action::Exit {
                return Ok(verdict);
            }
            if verdict.action != Action::Next {
                match &worst {
                    Some(current) if !verdict.outranks(current) => warnings.push(reason(verdict)),
                    Some(current) => {
                        warnings.push(reason(current.clone()));
                        worst = Some(verdict);
                    }
                    None => worst = Some(verdict),
                }
            }
        }
        Ok(worst.unwrap_or_else(Verdict::next))
    }

    /// Calls one function, `ctx` first. A Lua error is a config failure that
    /// names the function (spec §7).
    fn call(
        &mut self,
        frame: &Frame<'_>,
        hook: Hook,
        function: &Function,
        args: Vec<Value>,
        said: &SaidBy,
    ) -> Result<Option<Value>, Failure> {
        if function.scope != MapScope::Chapter {
            return Err(broke(
                frame,
                hook,
                Some(function),
                format!(
                    "{} has scope {:?}, and this build runs functions on a chapter",
                    function.id, function.scope
                ),
            ));
        }
        let vm = self.pool.vm(function);
        let settings = self.ws.settings().to_json();
        let unit = frame.unit.to_string();
        let ctx = Call {
            stage: frame.step.stage().name(),
            step: frame.step.name(),
            scope: "chapter",
            unit: &unit,
            part: None,
            attempt: frame.attempt,
            params: &function.params,
            input: &frame.input.value,
            artifacts: &frame.artifacts,
            book: &self.book,
            settings: &settings,
            feedback: frame.feedback,
            seed: seed(frame.key),
        };
        let broke_ = |fault: Fault| broke(frame, hook, Some(function), fault);
        let mut all = vec![vm.context(&ctx, said).map_err(broke_)?];
        for arg in &args {
            all.push(vm.to_lua(arg).map_err(broke_)?);
        }
        let back = vm.call(part(function, hook), all).map_err(broke_)?;
        back.map(|back| vm.from_lua(&back))
            .transpose()
            .map_err(broke_)
    }

    /// The kernel op: what a step does where no function has to.
    fn act(&self, op: KernelOp, input: &Value) -> Result<Value> {
        match op {
            KernelOp::Clean => {
                let input: CrawlResult = serde_json::from_value(input.clone())?;
                Ok(serde_json::to_value(clean::clean(&input))?)
            }
        }
    }

    /// The artifact a step reads, as the store holds it.
    fn input(&self, contract: &'static str, unit: &Unit) -> Result<Input> {
        let record = self
            .ws
            .ledger()
            .current(contract, unit)
            .with_context(|| format!("no {contract} for {unit}"))?;
        Ok(Input {
            contract,
            key: record.key,
            value: self.ws.store().get_json(&record.hash)?,
        })
    }

    /// Stores one attempt and records it. The first accepted one is the
    /// artifact; the others stay in history (spec §9).
    fn keep(
        &mut self,
        frame: &Frame<'_>,
        status: Status,
        value: &Value,
        warnings: Vec<Value>,
    ) -> Result<()> {
        let hash = self.ws.store().put_json(value)?;
        let record = ArtifactRecord {
            contract: frame.writes.to_owned(),
            version: shape(frame.writes)?,
            key: frame.key,
            hash,
            unit: *frame.unit,
            step: Some(frame.step),
            inputs: vec![frame.input.key],
            attempt: frame.attempt,
            status,
            implementation: Some(frame.implementation),
            warnings,
        };
        self.ws.ledger_mut().append(LogKind::Artifact { record })?;
        Ok(())
    }

    /// Refuses an attempt for a reason of the kernel's own: the verdict is
    /// recorded, then the attempt.
    fn refuse(&mut self, frame: &Frame<'_>, code: &str, why: &str, value: &Value) -> Result<()> {
        self.ws.ledger_mut().append(LogKind::Verdict {
            unit: *frame.unit,
            step: frame.step,
            attempt: frame.attempt,
            key: frame.key,
            action: Action::Retry,
            code: Some(code.to_owned()),
            why: Some(why.to_owned()),
            by: None,
        })?;
        self.keep(frame, Status::Rejected, value, Vec::new())
    }

    /// Records a failure, which waits for an op; anything else passes as it is.
    fn settle(&mut self, unit: &Unit, key: Key, outcome: Outcome) -> Result<Outcome> {
        if let Outcome::Fail(failure) = &outcome {
            self.ws.ledger_mut().append(LogKind::Failed {
                failure: failure.clone(),
                unit: *unit,
                key,
            })?;
        }
        Ok(outcome)
    }

    /// The last verdict of the step on the unit, as `code: why`.
    fn complaint(&self, unit: &Unit, step: StepId) -> Option<String> {
        self.ws
            .ledger()
            .events()
            .iter()
            .rev()
            .find_map(|event| match &event.kind {
                LogKind::Verdict {
                    unit: at,
                    step: of,
                    code,
                    why,
                    ..
                } if *at == *unit && *of == step => Some(format!(
                    "{}: {}",
                    code.as_deref().unwrap_or("no code"),
                    why.as_deref().unwrap_or("no why")
                )),
                _ => None,
            })
    }
}

/// A Lua error: the run stops and names the function (spec §7).
fn broke(
    frame: &Frame<'_>,
    hook: Hook,
    function: Option<&Function>,
    why: impl std::fmt::Display,
) -> Failure {
    Failure::new(
        FailureKind::Config,
        format!("lua.{}.{hook}", frame.step),
        match function {
            Some(function) => format!("{}: {why}", function.id),
            None => why.to_string(),
        },
        frame.step,
        frame.attempt,
    )
}

/// The part a hook calls. A function is on a chain only when it holds that part.
fn part(function: &Function, hook: Hook) -> &LuaFunction {
    match hook {
        Hook::Pre => function.parts.pre.as_ref(),
        Hook::Request => function.parts.request.as_ref(),
        Hook::Post => function.parts.post.as_ref(),
        Hook::Gate => function.parts.gate.as_ref(),
        Hook::Prompt => None,
    }
    .unwrap_or_else(|| unreachable!("{} has no {hook} part", function.id))
}

/// A verdict that lost, as the artifact keeps it.
fn reason(verdict: Verdict) -> Value {
    json!({ "code": verdict.code, "why": verdict.why })
}

/// The asks a step may spend (spec §8): what `settings.budget.asks` lists for
/// it, and one when it is not listed.
fn asks(settings: &crate::settings::Settings, step: StepId) -> u32 {
    settings
        .get("budget.asks")
        .and_then(Value::as_array)
        .and_then(|lines| {
            lines
                .iter()
                .find(|line| line.get("step").and_then(Value::as_str) == Some(step.name()))
        })
        .and_then(|line| line.get("asks"))
        .and_then(Value::as_u64)
        .map_or(1, |asks| asks.min(u32::MAX as u64) as u32)
}

/// `ctx.rand` is seeded from the artifact key.
fn seed(key: Key) -> u64 {
    u64::from_le_bytes(key.as_bytes()[..8].try_into().expect("eight bytes"))
}

/// A contract's version.
fn shape(contract: &str) -> Result<[u8; 2]> {
    version(contract).map_err(anyhow::Error::msg)
}

/// The newest artifact of a contract, as JSON; `null` when there is none.
fn stored(ws: &Workspace, contract: &str) -> Result<Value> {
    match ws.ledger().current(contract, &Unit::Book) {
        Some(record) => ws.store().get_json(&record.hash),
        None => Ok(Value::Null),
    }
}
