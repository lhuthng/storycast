//! The loop that runs one step on one unit: `pre`, the action, `post`, the
//! gate and the store (spec §5, §8, §9).

mod assemble;
#[cfg(test)]
mod attribution;
mod bible;
mod cast;
#[cfg(test)]
mod clean_tests;
mod jump;
mod lay;
mod lines;
pub(crate) mod manual;
mod merge;
pub(crate) use lay::{lay, record_current, Act, Laid, Laying};
mod model;
mod part;
mod prepare;
pub(crate) mod schedule;
mod sound;
#[cfg(test)]
mod speak;
#[cfg(test)]
mod staging;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::{bail, Result};
use mlua::{Function as LuaFunction, Value as LuaValue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chain::Chain;
use crate::contracts::{fits, shaped, version};
use crate::decl::decl;
use crate::failure::{Action, Failure, FailureKind, Verdict};
use crate::host;
use crate::ids::{PartId, Unit};
use crate::keys::{Hash32, Key};
use crate::ledger::{ArtifactRecord, LogKind, Status};
use crate::lua::{Context as Call, Fault, Said};
use crate::script::{MapScope, Script};
use crate::steps::{Hook, Scope, StepId};
use crate::workspace::Workspace;

/// How a step ended on a unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Next,
    Jump {
        to: StepId,
        scope: Scope,
        feedback: String,
    },
    Fail(Failure),
}

/// What every hook of one attempt is told: the same for all of them.
pub(crate) struct Frame<'a> {
    pub(crate) step: StepId,
    pub(crate) unit: &'a Unit,
    pub(crate) attempt: u32,
    /// The part of the step's text this call is for, from 1.
    part: Option<u32>,
    feedback: &'a [String],
    /// `ctx.input`.
    input: &'a Value,
    /// `ctx.artifacts`.
    artifacts: &'a Value,
    /// The keys of what the step reads.
    pub(crate) inputs: &'a [Key],
    /// The one contract it reads, when it reads only that.
    contract: Option<&'static str>,
    pub(crate) key: Key,
    pub(crate) writes: &'static str,
    pub(crate) implementation: Hash32,
}

/// How one attempt ended.
pub(crate) enum Tried {
    /// The step asks again, having learned `feedback`.
    Again(Option<String>),
    Done(Outcome),
}

pub(crate) type SaidBy = Rc<RefCell<Said>>;

#[derive(Debug, Clone, Default)]
pub(crate) struct CallMeta {
    pub provider: String,
    pub tier: String,
    pub requested_model: Option<String>,
    pub latency_ms: Option<u64>,
}

/// One step run: the workspace, its functions, and what the functions may see.
pub struct Runner<'a> {
    pub(crate) ws: &'a mut Workspace,
    pub(crate) chain: &'a Chain,
    /// What `ctx.model` shows in digest: the provider's manifest, or `{}`.
    model: Value,
    /// What `ctx.model` shows in render: the engine's manifest, or `{}`.
    engine_model: Value,
    /// What `ctx.log` said, for the run's log.
    logs: Vec<String>,
    net: std::rc::Rc<std::cell::RefCell<crate::host::Net>>,
    pub(crate) call_meta: Option<CallMeta>,
}

impl<'a> Runner<'a> {
    /// Opens what the functions may see beside their input.
    pub fn new(ws: &'a mut Workspace, chain: &'a Chain) -> Result<Runner<'a>> {
        let net = crate::host::Net::new(
            ws.store().clone(),
            chain.allow_private(),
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
        let model = match crate::models::effective_default(ws.settings(), Some(chain.providers()))
            .and_then(|default| chain.providers().get(&default.provider))
            .or_else(|| chain.provider())
        {
            Some(provider) => serde_json::to_value(provider)?,
            None => json!({}),
        };
        let engine_model = match chain.engine() {
            Some(engine) => engine.manifest.clone(),
            None => json!({}),
        };
        Ok(Runner {
            ws,
            chain,
            model,
            engine_model,
            logs: Vec::new(),
            net,
            call_meta: None,
        })
    }

    /// Takes what `ctx.log` said so far: the run's log.
    pub(crate) fn logs_out(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    /// Runs `step` on `unit`: `pre`, the action, `post`, the gate, the store.
    /// A retry loops in here until the step's asks are spent (spec §5).
    pub fn run(&mut self, step: StepId, unit: &Unit) -> Result<Outcome> {
        let laid: Laid = match lay(self.ws, self.chain, unit, step)? {
            Laying::Ready(laid) => laid,
            Laying::Waiting => bail!("{step} on {unit} waits for what it reads"),
            Laying::Unavailable => bail!("{step} cannot run in this build"),
            Laying::Skipped(why) => bail!("{step} does not apply on {unit}: {why}"),
        };
        // Publish once: the first accepted attempt is the artifact (spec §9).
        let published = if step == StepId::RenderLines {
            let Unit::Chapter { id: chapter } = *unit else {
                bail!("{step} runs on a chapter")
            };
            let title = laid
                .input
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("");
            match laid.inputs.first().copied() {
                Some(script_key) => match crate::lines::plan_takes(
                    self.ws,
                    self.chain,
                    chapter,
                    script_key,
                    title,
                    &laid.input,
                    laid.implementation,
                ) {
                    Ok(planned) => crate::lines::takes_current(self.ws, &planned),
                    Err(_) => false,
                },
                None => false,
            }
        } else if step == StepId::RenderSound {
            let Unit::Chapter { id: chapter } = *unit else {
                bail!("{step} runs on a chapter")
            };
            let count = sound::cue_count(&laid.input)?;
            count == 0
                || (1..=count).all(|cue| {
                    self.ws
                        .ledger()
                        .latest(
                            laid.writes,
                            &crate::sounds::take_unit(chapter, cue as u32),
                            Some(step),
                        )
                        .is_some_and(|record| lay::record_current(self.ws, step, record, &laid))
                })
        } else if step == StepId::MergeMix {
            ["ChapterAudio", "CueSheet"].iter().all(|contract| {
                self.ws
                    .ledger()
                    .latest(contract, unit, Some(step))
                    .is_some_and(|record| lay::record_current(self.ws, step, record, &laid))
            })
        } else if decl(step).writes_parts {
            let Unit::Chapter { id: chapter } = *unit else {
                bail!("{step} runs on a chapter")
            };
            let count = laid.part_count.unwrap_or(0);
            count == 0
                || (1..=count).all(|index| {
                    self.ws
                        .ledger()
                        .latest(
                            laid.writes,
                            &Unit::Part {
                                id: PartId {
                                    chapter,
                                    index: index as u16,
                                },
                            },
                            Some(step),
                        )
                        .is_some_and(|record| lay::record_current(self.ws, step, record, &laid))
                })
        } else {
            self.ws
                .ledger()
                .latest(laid.writes, unit, Some(step))
                .is_some_and(|record| lay::record_current(self.ws, step, record, &laid))
                || (step == StepId::RenderSpeak && crate::speak::pinned_matches(self.ws, unit))
        };
        if published {
            return Ok(Outcome::Next);
        }
        let budget = asks(self.ws.settings(), step);
        let artifacts = self
            .ws
            .ledger()
            .attempts(laid.writes, unit, step, &laid.key);
        let spent = if decl(step).part_job {
            artifacts.max(self.ws.ledger().retries(unit, step, &laid.key))
        } else if step == StepId::RenderLines {
            let Unit::Chapter { id: chapter } = *unit else {
                bail!("{step} runs on a chapter")
            };
            let title = laid
                .input
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("");
            laid.inputs
                .first()
                .copied()
                .and_then(|script_key| {
                    crate::lines::plan_takes(
                        self.ws,
                        self.chain,
                        chapter,
                        script_key,
                        title,
                        &laid.input,
                        laid.implementation,
                    )
                    .ok()
                    .map(|planned| crate::lines::attempts_spent(self.ws, &planned))
                })
                .unwrap_or(0)
        } else if step == StepId::RenderSound {
            let Unit::Chapter { id: chapter } = *unit else {
                bail!("{step} runs on a chapter")
            };
            let count = sound::cue_count(&laid.input)?;
            sound::attempts_spent(self.ws, chapter, count, &laid.key)
        } else {
            artifacts
        };
        let mut feedback = laid.feedback.clone();
        for attempt in spent + 1..=budget {
            let frame = Frame {
                step,
                unit,
                attempt,
                part: None,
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
        // A driver splits its text before pre hooks so hook edits cannot move marks.
        let mapped = if matches!(act, Act::Driver) {
            frame.input.clone()
        } else {
            match self.maps(frame, Hook::Pre, frame.input.clone(), &said) {
                Ok(mapped) => mapped,
                Err(failure) => return self.stopped(frame, &said, failure),
            }
        };
        if let Some(contract) = frame.contract {
            if let Err(why) = fits(contract, &mapped) {
                let code = format!("contract.{contract}");
                self.refuse(frame, &code, &why, &mapped)?;
                return Ok(Tried::Again(None));
            }
        }
        let raw = match act {
            Act::Driver => {
                return crate::speak::step(self, frame, &mapped, &said);
            }
            Act::Program(function) => {
                if decl(frame.step).parts {
                    return prepare::step(self, frame, &mapped, function, &said);
                }
                if frame.step == StepId::RenderLines {
                    return lines::step(self, frame, &mapped, function, &said);
                }
                if frame.step == StepId::RenderSound {
                    return sound::render_step(self, frame, &mapped, function, &said);
                }
                if frame.step == StepId::MergeMix {
                    return merge::render_step(self, frame, &mapped, function, &said);
                }
                let args = match frame.step {
                    StepId::DigestAssemble => vec![
                        mapped.clone(),
                        assemble::context(self.ws, frame.unit, &mapped)?,
                    ],
                    StepId::RenderCast => {
                        vec![mapped.clone(), cast::context(self.ws, self.chain, &mapped)?]
                    }
                    _ => vec![mapped.clone()],
                };
                match self.call(frame, None, function, args, &said) {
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
            Act::Model => {
                let row = decl(frame.step);
                return if frame.step == StepId::DigestSound {
                    sound::digest_step(self, frame, &mapped, &said)
                } else if row.all_parts {
                    bible::step(self, frame, &mapped, &said)
                } else if row.part_job {
                    part::step(self, frame, &mapped, &said)
                } else {
                    model::step(self, frame, &mapped, &said)
                };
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
                Ok(mut value) => {
                    if frame.step == StepId::DigestAssemble {
                        if let Ok(mut script) =
                            serde_json::from_value::<crate::contracts::Script>(value.clone())
                        {
                            assemble::split_midline_hits(&mut script);
                            value = serde_json::to_value(script)?;
                        }
                    }
                    if let Err(why) = crate::invariants::check(
                        self.ws, frame.step, frame.unit, &value, self.chain, &mapped,
                    ) {
                        let code = format!("contract.{}", frame.writes);
                        self.refuse(frame, &code, &why, &value)?;
                        return Ok(Tried::Again(Some(why)));
                    }
                    self.keep(frame, Status::Accepted, &value, warnings)?;
                    Ok(Tried::Done(Outcome::Next))
                }
                Err(why) => {
                    let code = format!("contract.{}", frame.writes);
                    self.refuse(frame, &code, &why, &output)?;
                    Ok(Tried::Again(Some(why)))
                }
            },
            Action::Retry => {
                self.keep(frame, Status::Rejected, &output, warnings)?;
                Ok(Tried::Again(verdict.feedback))
            }
            Action::Back => {
                self.keep(frame, Status::Rejected, &output, warnings)?;
                let outcome = self.resolve_back(frame, verdict.feedback)?;
                Ok(Tried::Done(outcome))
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
    pub(crate) fn stopped(
        &mut self,
        frame: &Frame<'_>,
        said: &SaidBy,
        failure: Failure,
    ) -> Result<Tried> {
        self.take_logs(frame, said);
        Ok(Tried::Done(Outcome::Fail(failure)))
    }

    pub(crate) fn take_logs(&mut self, frame: &Frame<'_>, said: &SaidBy) {
        self.logs.extend(
            said.borrow()
                .logs
                .iter()
                .map(|line| format!("{} {}: {line}", frame.unit, frame.step)),
        );
    }

    /// The functions at a map hook, in order. Each gets what the previous one
    /// returned; returning nothing passes it through (spec §3).
    pub(crate) fn maps(
        &mut self,
        frame: &Frame<'_>,
        hook: Hook,
        value: Value,
        said: &SaidBy,
    ) -> Result<Value, Failure> {
        let mut value = value;
        for function in self.chain.chain_at(frame.step, hook) {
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
    pub(crate) fn gate(
        &mut self,
        frame: &Frame<'_>,
        output: &Value,
        said: &SaidBy,
        warnings: &mut Vec<Value>,
    ) -> Result<Verdict, Failure> {
        let mut worst: Option<Verdict> = None;
        for function in self.chain.chain_at(frame.step, Hook::Gate) {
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
            if verdict.action == Action::Back && crate::steps::prev(frame.step).is_none() {
                return Err(broke(
                    frame,
                    Hook::Gate.name(),
                    Some(&function),
                    format!("{} has no previous step to go back to", frame.step),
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
        function: &Script,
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
        let vm = self.chain.vm(function);
        let settings = self.ws.settings().to_json();
        let vocab = self.chain.vocab_for_call();
        let unit = frame.unit.to_string();
        let book = self
            .book_for(frame)
            .map_err(|e| broke(frame, name(hook), Some(function), e))?;
        let model_value = if frame.step.stage() == crate::steps::Stage::Render {
            self.engine_model.clone()
        } else {
            crate::models::primary_provider(
                self.ws.settings(),
                self.chain.providers(),
                frame.step,
            )
            .or_else(|| self.chain.provider())
            .and_then(|provider| serde_json::to_value(provider).ok())
            .unwrap_or_else(|| self.model.clone())
        };
        let model = &model_value;
        let jumps_value = Value::Array(
            self.chain
                .jumps(frame.step)
                .iter()
                .map(|jump| {
                    json!({
                        "to": jump.to.name(),
                        "scope": jump.scope,
                        "times": jump.times,
                    })
                })
                .collect(),
        );
        let ctx = Call {
            stage: frame.step.stage().name(),
            step: frame.step.name(),
            scope: scope_of(frame.unit),
            unit: &unit,
            part: frame.part,
            attempt: frame.attempt,
            params: &function.params,
            input: frame.input,
            artifacts: frame.artifacts,
            model,
            book: &book,
            vocab: &vocab,
            settings: &settings,
            feedback: frame.feedback,
            jumps: &jumps_value,
            seed: if frame.step == StepId::RenderCast {
                let mut buf = [0u8; 8];
                getrandom::getrandom(&mut buf).expect("os entropy for cast seed");
                u64::from_le_bytes(buf)
            } else {
                seed(frame.key)
            },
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

    /// What `ctx.book` shows for one call: the tree, the bible snapshot and
    /// the cast. `digest.bible` sees the bible as of the chapter before;
    /// other chapter and part steps see it as of their chapter; the book sees
    /// the full bible.
    fn book_for(&self, frame: &Frame<'_>) -> Result<Value> {
        let book: crate::book::Book = self.ws.tree()?;
        let bible = crate::bible::current(self.ws)?;
        let snapshot = match *frame.unit {
            Unit::Book => bible,
            Unit::Chapter { id } => {
                if frame.step == StepId::DigestBible {
                    let chapters = book.chapters();
                    let previous = chapters
                        .iter()
                        .position(|chapter| *chapter == id)
                        .and_then(|at| at.checked_sub(1))
                        .map(|at| chapters[at]);
                    match previous {
                        Some(previous) => bible.as_of(&book, Some(previous)),
                        None => crate::bible::Bible::empty(),
                    }
                } else {
                    bible.as_of(&book, Some(id))
                }
            }
            Unit::Part { id } => bible.as_of(&book, Some(id.chapter)),
            Unit::Take { .. } => bible,
        };
        Ok(json!({
            "Book": book,
            "Bible": snapshot,
            "Cast": stored(self.ws, "Cast")?,
        }))
    }

    /// Stores one attempt and records it. The first accepted one is the
    /// artifact; the others stay in history (spec §9).
    pub(crate) fn keep(
        &mut self,
        frame: &Frame<'_>,
        status: Status,
        value: &Value,
        warnings: Vec<Value>,
    ) -> Result<()> {
        self.keep_at(frame, *frame.unit, status, value, warnings)
    }

    /// Stores one attempt on `unit`, for the step that writes on other units
    /// than its own: one take for each of a chapter's speech lines or cues.
    fn keep_at(
        &mut self,
        frame: &Frame<'_>,
        unit: Unit,
        status: Status,
        value: &Value,
        warnings: Vec<Value>,
    ) -> Result<()> {
        let key = frame.key;
        self.keep_at_key(frame, unit, key, status, value, warnings)
    }

    /// Stores one attempt on `unit` under `key`, for a step that keeps
    /// each of its outputs under its own key.
    pub(crate) fn keep_at_key(
        &mut self,
        frame: &Frame<'_>,
        unit: Unit,
        key: Key,
        status: Status,
        value: &Value,
        warnings: Vec<Value>,
    ) -> Result<()> {
        self.keep_named_at_key(frame, frame.writes, unit, key, status, value, warnings)
    }

    /// Stores one attempt of `contract` on `unit` under `key`, for a step
    /// that keeps more than one contract.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn keep_named_at_key(
        &mut self,
        frame: &Frame<'_>,
        contract: &str,
        unit: Unit,
        key: Key,
        status: Status,
        value: &Value,
        warnings: Vec<Value>,
    ) -> Result<()> {
        let hash = self.ws.store().put_json(value)?;
        let record = ArtifactRecord {
            contract: contract.to_owned(),
            version: version(contract).map_err(anyhow::Error::msg)?,
            key,
            hash,
            unit,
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
    pub(crate) fn refuse(
        &mut self,
        frame: &Frame<'_>,
        code: &str,
        why: &str,
        value: &Value,
    ) -> Result<()> {
        self.refuse_at(frame, *frame.unit, code, why, value)
    }

    /// Refuses an attempt on `unit`.
    fn refuse_at(
        &mut self,
        frame: &Frame<'_>,
        unit: Unit,
        code: &str,
        why: &str,
        value: &Value,
    ) -> Result<()> {
        let key = frame.key;
        self.refuse_at_key(frame, unit, key, code, why, value)
    }

    /// Refuses an attempt on `unit` under `key`.
    pub(crate) fn refuse_at_key(
        &mut self,
        frame: &Frame<'_>,
        unit: Unit,
        key: Key,
        code: &str,
        why: &str,
        value: &Value,
    ) -> Result<()> {
        self.refuse_named_at_key(frame, frame.writes, unit, key, code, why, value)
    }

    /// Refuses an attempt of `contract` on `unit` under `key`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn refuse_named_at_key(
        &mut self,
        frame: &Frame<'_>,
        contract: &str,
        unit: Unit,
        key: Key,
        code: &str,
        why: &str,
        value: &Value,
    ) -> Result<()> {
        self.ws.ledger_mut().append(LogKind::Verdict {
            unit,
            step: frame.step,
            attempt: frame.attempt,
            key,
            action: Action::Retry,
            code: Some(code.to_owned()),
            why: Some(why.to_owned()),
            by: None,
        })?;
        self.keep_named_at_key(
            frame,
            contract,
            unit,
            key,
            Status::Rejected,
            value,
            Vec::new(),
        )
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

    /// The last non-passing verdict of the step on the unit, as `code: why`.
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
                    action,
                    code,
                    why,
                    ..
                } if *at == *unit
                    && *of == step
                    && *action != crate::failure::Action::Next =>
                {
                    Some(format!(
                        "{}: {}",
                        code.as_deref().unwrap_or("no code"),
                        why.as_deref().unwrap_or("no why")
                    ))
                }
                _ => None,
            })
    }
}

/// A Lua error: the run stops and names the function (spec §7).
fn broke(
    frame: &Frame<'_>,
    part: &str,
    function: Option<&Script>,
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
fn part(function: &Script, hook: Option<Hook>) -> &LuaFunction {
    match hook {
        Some(Hook::Pre) => function.parts.pre.as_ref(),
        Some(Hook::Request) => function.parts.request.as_ref(),
        Some(Hook::Effect) => function.parts.effect.as_ref(),
        Some(Hook::Post) => function.parts.post.as_ref(),
        Some(Hook::Gate) => function.parts.gate.as_ref(),
        Some(Hook::Prompt) => match &function.parts.prompt {
            Some(crate::script::Prompt::Built(f)) => Some(f),
            _ => None,
        },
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

/// Adds a pending feedback list to the end of a user message.
pub(super) fn feedback_tail(message: &mut String, feedback: &[String]) {
    if feedback.is_empty() {
        return;
    }
    message.push_str("\n\nFeedback:");
    for line in feedback {
        message.push('\n');
        message.push_str(line);
    }
}

/// `ctx.rand` is seeded from the artifact key.
pub(crate) fn seed(key: Key) -> u64 {
    u64::from_le_bytes(key.as_bytes()[..8].try_into().expect("eight bytes"))
}

/// The newest artifact of a contract, as JSON; `null` when there is none.
fn stored(ws: &Workspace, contract: &str) -> Result<Value> {
    match ws.ledger().current(contract, &Unit::Book) {
        Some(record) => ws.store().get_json(&record.hash),
        None => Ok(Value::Null),
    }
}
