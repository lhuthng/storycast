//! The loop that runs one step on one unit: `pre`, the action, `post`, the
//! gate and the store (spec §5, §8, §9).

mod clean;
mod lay;
pub(crate) use lay::{lay, Act, Laid, Laying};
pub(crate) mod schedule;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::{bail, Result};
use mlua::{Function as LuaFunction, Value as LuaValue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contracts::{fits, shaped, version, CrawlResult};
use crate::decl::KernelOp;
use crate::failure::{Action, Failure, FailureKind, Verdict};
use crate::functions::{Function, MapScope, Pool};
use crate::host;
use crate::ids::Unit;
use crate::keys::{Hash32, Key};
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

/// What every hook of one attempt is told: the same for all of them.
struct Frame<'a> {
    step: StepId,
    unit: &'a Unit,
    attempt: u32,
    feedback: &'a [String],
    /// `ctx.input`.
    input: &'a Value,
    /// `ctx.artifacts`.
    artifacts: &'a Value,
    /// The keys of what the step reads.
    inputs: &'a [Key],
    /// The one contract it reads, when it reads only that.
    contract: Option<&'static str>,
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
    net: std::rc::Rc<std::cell::RefCell<crate::host::Net>>,
}

impl<'a> Runner<'a> {
    /// Opens what the functions may see beside their input.
    pub fn new(ws: &'a mut Workspace, pool: &'a Pool) -> Result<Runner<'a>> {
        let book = json!({
            "Book": serde_json::to_value(ws.tree()?)?,
            "Cast": stored(ws, "Cast")?,
        });
        let net = crate::host::Net::new(
            ws.store().clone(),
            pool.allow_private(),
            crate::host::delay(),
        )?;
        let net = match ws
            .settings()
            .get("crawl.params.requests")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n >= 1)
        {
            Some(requests) => net.budget(requests),
            None => net,
        };
        let net = Rc::new(RefCell::new(net));
        Ok(Runner {
            ws,
            pool,
            book,
            logs: Vec::new(),
            net,
        })
    }

    /// Takes what `ctx.log` said so far: the run's log.
    pub(crate) fn logs_out(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    /// Runs `step` on `unit`: `pre`, the action, `post`, the gate, the store.
    /// A retry loops in here until the step's asks are spent (spec §5).
    pub fn run(&mut self, step: StepId, unit: &Unit) -> Result<Outcome> {
        let laid: Laid = match lay(self.ws, self.pool, unit, step)? {
            Laying::Ready(laid) => laid,
            Laying::Waiting => bail!("{step} on {unit} waits for what it reads"),
            Laying::Unavailable => bail!("{step} cannot run in this build"),
        };
        // Publish once: the first accepted attempt is the artifact (spec §9).
        let published = self
            .ws
            .ledger()
            .latest(laid.writes, unit, Some(step))
            .is_some_and(|record| record.key == laid.key);
        if published {
            return Ok(Outcome::Next);
        }
        let budget = asks(self.ws.settings(), step);
        let spent = self
            .ws
            .ledger()
            .attempts(laid.writes, unit, step, &laid.key);
        let mut feedback = Vec::new();
        for attempt in spent + 1..=budget {
            let frame = Frame {
                step,
                unit,
                attempt,
                feedback: &feedback,
                input: &laid.input,
                artifacts: &laid.artifacts,
                inputs: &laid.inputs,
                contract: laid.contract,
                key: laid.key,
                writes: laid.writes,
                implementation: laid.implementation,
            };
            match self.attempt(&frame, &laid.act)? {
                Tried::Again(learned) => feedback.extend(learned),
                Tried::Done(outcome) => return self.settle(unit, laid.key, outcome),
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
        self.settle(unit, laid.key, Outcome::Fail(failure))
    }

    /// One attempt: `pre`, the action, `post`, the gate, then the contract.
    fn attempt(&mut self, frame: &Frame<'_>, act: &Act) -> Result<Tried> {
        self.net.borrow_mut().begin(frame.step, frame.attempt);
        let said: SaidBy = Rc::new(RefCell::new(Said::default()));
        let mapped = match self.maps(frame, Hook::Pre, frame.input.clone(), &said) {
            Ok(mapped) => mapped,
            Err(failure) => return self.stopped(frame, &said, failure),
        };
        if let Some(contract) = frame.contract {
            if let Err(why) = fits(contract, &mapped) {
                let code = format!("contract.{contract}");
                self.refuse(frame, &code, &why, &mapped)?;
                return Ok(Tried::Again(None));
            }
        }
        let raw = match act {
            Act::Op(op) => self.act(*op, &mapped)?,
            Act::Program(function) => {
                match self.call(frame, None, function, vec![mapped.clone()], &said) {
                    Ok(Some(raw)) => raw,
                    Ok(None) => {
                        let failure = broke(
                            frame,
                            "program",
                            Some(function),
                            "its program returned nothing",
                        );
                        return self.stopped(frame, &said, failure);
                    }
                    Err(failure) => return self.stopped(frame, &said, failure),
                }
            }
        };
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
            Action::Next => match shaped(frame.writes, &output) {
                // The store holds the contract's shape, nothing the contract has no field for.
                Ok(value) => {
                    self.keep(frame, Status::Accepted, &value, warnings)?;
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
                args.push(frame.input.clone());
            }
            if let Some(back) = self.call(frame, Some(hook), &function, args, said)? {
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
            let back = self.call(
                frame,
                Some(Hook::Gate),
                &function,
                vec![output.clone()],
                said,
            )?;
            let verdict = match back {
                None => Verdict::next(),
                Some(value) => Verdict::parse(&value).map_err(|why| {
                    broke(
                        frame,
                        Hook::Gate.name(),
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
                    Hook::Gate.name(),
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
                .map_err(|e| broke(frame, Hook::Gate.name(), Some(&function), e))?;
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

    /// Calls one function, `ctx` first. `hook` is `None` for a program. A
    /// failure a host call raised is that failure; any other Lua error is a
    /// config failure that names the function (spec §7, §8).
    fn call(
        &mut self,
        frame: &Frame<'_>,
        hook: Option<Hook>,
        function: &Function,
        args: Vec<Value>,
        said: &SaidBy,
    ) -> Result<Option<Value>, Failure> {
        if function.scope != MapScope::Chapter {
            return Err(broke(
                frame,
                name(hook),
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
            scope: scope_of(frame.unit),
            unit: &unit,
            part: None,
            attempt: frame.attempt,
            params: &function.params,
            input: frame.input,
            artifacts: frame.artifacts,
            book: &self.book,
            settings: &settings,
            feedback: frame.feedback,
            seed: seed(frame.key),
        };
        let broke_ = |fault: Fault| broke(frame, name(hook), Some(function), fault);
        let table = match vm.context(&ctx, said).map_err(broke_)? {
            LuaValue::Table(table) => table,
            _ => unreachable!("ctx is a table"),
        };
        host::on_ctx(
            vm,
            &table,
            function,
            self.net.clone(),
            self.ws.store().clone(),
        )
        .map_err(broke_)?;
        let mut all = vec![LuaValue::Table(table)];
        for arg in &args {
            all.push(vm.to_lua(arg).map_err(broke_)?);
        }
        // What a host call raised earlier is not this call's to answer for.
        let _ = self.net.borrow_mut().raised();
        let back = vm.call(part(function, hook), all).map_err(|fault| {
            self.net
                .borrow_mut()
                .raised()
                .unwrap_or_else(|| broke(frame, name(hook), Some(function), fault))
        })?;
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
            version: version(frame.writes).map_err(anyhow::Error::msg)?,
            key: frame.key,
            hash,
            unit: *frame.unit,
            step: Some(frame.step),
            inputs: frame.inputs.to_vec(),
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

    fn settle(&mut self, unit: &Unit, key: Key, outcome: Outcome) -> Result<Outcome> {
        if let Outcome::Fail(failure) = &outcome {
            // One that comes back is the run's to retry, and is recorded only
            // when its tries are spent (spec §8).
            if !failure.comes_back() {
                self.ws.ledger_mut().append(LogKind::Failed {
                    failure: failure.clone(),
                    unit: *unit,
                    key,
                })?;
            }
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
    part: &str,
    function: Option<&Function>,
    why: impl std::fmt::Display,
) -> Failure {
    Failure::new(
        FailureKind::Config,
        format!("lua.{}.{part}", frame.step),
        match function {
            Some(function) => format!("{}: {why}", function.id),
            None => why.to_string(),
        },
        frame.step,
        frame.attempt,
    )
}

/// The part a hook calls: a hook's own, or the program. A function is on a
/// chain only when it holds that part.
fn part(function: &Function, hook: Option<Hook>) -> &LuaFunction {
    match hook {
        Some(Hook::Pre) => function.parts.pre.as_ref(),
        Some(Hook::Request) => function.parts.request.as_ref(),
        Some(Hook::Post) => function.parts.post.as_ref(),
        Some(Hook::Gate) => function.parts.gate.as_ref(),
        Some(Hook::Prompt) => None,
        None => function.parts.program.as_ref(),
    }
    .unwrap_or_else(|| unreachable!("{} has no {} part", function.id, name(hook)))
}

/// How a part is named in a failure.
fn name(hook: Option<Hook>) -> &'static str {
    hook.map_or("program", Hook::name)
}

/// What `ctx.step.scope` says for a unit.
fn scope_of(unit: &Unit) -> &'static str {
    match unit {
        Unit::Book => "book",
        Unit::Chapter { .. } => "chapter",
        Unit::Part { .. } => "part",
        Unit::Take { .. } => "take",
    }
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

/// The newest artifact of a contract, as JSON; `null` when there is none.
fn stored(ws: &Workspace, contract: &str) -> Result<Value> {
    match ws.ledger().current(contract, &Unit::Book) {
        Some(record) => ws.store().get_json(&record.hash),
        None => Ok(Value::Null),
    }
}
