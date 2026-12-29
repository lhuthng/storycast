//! Manual prompt generation and validated answer submission for model steps.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::lay::{lay, record_current, Laying};
use super::{bible, feedback_tail, model, part, sound, Frame, Runner, SaidBy};
use crate::chain::Chain;
use crate::contracts::{shaped, SoundCues};
use crate::decl::decl;
use crate::failure::Action;
use crate::ids::{ChapterId, PartId, Unit};
use crate::ledger::Status;
use crate::lua::Said;
use crate::parts;
use crate::provider::call::decode_content;
use crate::steps::{self, Hook, Kind, StepId};
use crate::workspace::Workspace;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualPartStatus {
    pub index: u16,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualChunkPrompt {
    pub index: usize,
    pub of: usize,
    pub char_count: usize,
    pub system: String,
    pub user: String,
    pub combined: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualPromptResponse {
    pub chapter_id: String,
    pub step: String,
    pub part_job: bool,
    pub parts: Vec<ManualPartStatus>,
    pub selected_part: Option<u16>,
    pub chunked: bool,
    pub default_chunks: usize,
    pub can_combine_single: bool,
    pub single_chunk: bool,
    pub chunks: Vec<ManualChunkPrompt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualSubmitResponse {
    pub ok: bool,
    pub step: String,
    pub unit: String,
    pub contract: String,
    pub warnings: Vec<Value>,
}

fn ensure_model_step(step: StepId) -> Result<()> {
    if steps::kind(step) != Kind::Model {
        bail!("{step} is not a model step and does not support manual prompts");
    }
    Ok(())
}

fn format_combined(system: &str, user: &str) -> String {
    format!("=== SYSTEM INSTRUCTIONS ===\n{system}\n\n=== USER INPUT ===\n{user}")
}

/// Lists all PreparedPart units for a chapter and their current status for a part-job step.
fn list_part_statuses(
    ws: &Workspace,
    chain: &Chain,
    chapter: ChapterId,
    step: StepId,
) -> Result<Vec<ManualPartStatus>> {
    let part_indices: Vec<u16> = parts::current_parts(ws, chain, chapter)
        .ids()
        .iter()
        .map(|p| p.index)
        .collect();
    let mut out = Vec::with_capacity(part_indices.len());
    for index in part_indices {
        let unit = Unit::Part {
            id: PartId { chapter, index },
        };
        let laid = match lay(ws, chain, &unit, step)? {
            Laying::Ready(laid) => Some(laid),
            _ => None,
        };
        let is_done = laid.as_ref().is_some_and(|l| {
            ws.ledger()
                .latest(l.writes, &unit, Some(step))
                .is_some_and(|rec| record_current(ws, step, rec, l))
        });
        let mut last_err: Option<String> = None;
        if !is_done {
            for (at, ev) in ws.ledger().events().iter().enumerate().rev() {
                if ws.ledger().redone(at, &unit, step) {
                    continue;
                }
                if let crate::ledger::LogKind::Failed {
                    failure,
                    unit: ev_unit,
                    ..
                } = &ev.kind
                {
                    if *ev_unit == unit && failure.blame == step {
                        last_err = Some(failure.why.clone());
                        break;
                    }
                }
            }
        }
        let status = if is_done {
            "done"
        } else if last_err.is_some() {
            "failed"
        } else if laid.is_some() {
            "pending"
        } else {
            "waiting"
        };
        out.push(ManualPartStatus {
            index,
            status: status.to_owned(),
            error: last_err,
        });
    }
    Ok(out)
}

/// Computes the exact chunk ranges used by `runner/model.rs`, plus whether
/// single-chunk combining is allowed for this step.
fn resolve_chunks(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    text: &str,
    single_chunk: bool,
    said: &SaidBy,
) -> Result<(Vec<Range<usize>>, usize, bool)> {
    let empty = model::piece(1, 1, &(0..0), "");
    let no_feedback: Vec<String> = Vec::new();
    let ef = model::with_part(frame, frame.attempt, &no_feedback, &empty, 1);
    let fixed = model::system_message_with_json_hint(r, true, &ef, said)
        .map(|msg| msg.chars().count() + 60)
        .unwrap_or(600);
    let context_provider = crate::models::provider_with_min_context(
        r.ws.settings(),
        r.chain.providers(),
        frame.step,
    )
    .or_else(|| r.chain.provider().cloned());
    let spec = context_provider
        .as_ref()
        .map(|p| p.spec(frame.step))
        .unwrap_or_default();
    let chars = parts::part_chars(r.ws.settings(), context_provider.as_ref(), &spec, fixed);
    let default_cuts = parts::cut(text, chars);
    let default_count = default_cuts.len().max(1);
    let can_combine = !decl(frame.step).writes_parts && default_count > 1;
    let cuts = if single_chunk && !decl(frame.step).writes_parts {
        if text.is_empty() {
            Vec::new()
        } else {
            std::iter::once(0..text.len()).collect()
        }
    } else if default_cuts.is_empty() && !text.is_empty() {
        std::iter::once(0..text.len()).collect()
    } else {
        default_cuts
    };
    Ok((cuts, default_count, can_combine))
}

/// Renders the exact prompt(s) for a chapter model step so the user can copy them
/// into an external chat model.
pub fn manual_prompt(
    ws: &mut Workspace,
    chain: &Chain,
    chapter: ChapterId,
    step: StepId,
    requested_part: Option<u16>,
    single_chunk: bool,
) -> Result<ManualPromptResponse> {
    ensure_model_step(step)?;
    let d = decl(step);

    let (unit, parts_list, selected_part) = if d.part_job {
        let statuses = list_part_statuses(ws, chain, chapter, step)?;
        if statuses.is_empty() {
            bail!("{step} waits for digest.prepare to produce parts for this chapter");
        }
        let chosen = requested_part.unwrap_or_else(|| {
            statuses
                .iter()
                .find(|p| p.status == "failed")
                .or_else(|| statuses.iter().find(|p| p.status == "pending"))
                .map(|p| p.index)
                .unwrap_or(statuses[0].index)
        });
        (
            Unit::Part {
                id: PartId {
                    chapter,
                    index: chosen,
                },
            },
            statuses,
            Some(chosen),
        )
    } else {
        (Unit::Chapter { id: chapter }, Vec::new(), None)
    };

    let laid = match lay(ws, chain, &unit, step)? {
        Laying::Ready(laid) => laid,
        Laying::Waiting => bail!("{step} on {unit} is waiting for upstream artifacts"),
        Laying::Unavailable => bail!("{step} is unavailable in this build"),
        Laying::Skipped(why) => bail!("{step} is skipped for this chapter: {why}"),
    };

    let prior = ws.ledger().attempts(laid.writes, &unit, step, &laid.key);
    let attempt = prior + 1;
    let feedback = laid.feedback.clone();

    let mut runner = Runner::new(ws, chain)?;
    let said: SaidBy = Rc::new(RefCell::new(Said::default()));
    let base_frame = Frame {
        step,
        unit: &unit,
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
    let mapped = runner
        .maps(&base_frame, Hook::Pre, laid.input.clone(), &said)
        .map_err(|f| anyhow::anyhow!("pre hook failed: {}", f.why))?;
    let frame = Frame {
        input: &mapped,
        ..base_frame
    };

    if d.parts && !d.part_job {
        let Some(text) = parts::text_of(&mapped) else {
            bail!("{step} has no text in its input");
        };
        let (cuts, default_chunks, can_combine_single) =
            resolve_chunks(&mut runner, &frame, &text, single_chunk, &said)?;
        let effective_single = single_chunk && !d.writes_parts;
        let mut chunks = Vec::with_capacity(cuts.len());
        for (at, range) in cuts.iter().enumerate() {
            let chunk_no = at + 1;
            let slice = &text[range.clone()];
            let input = model::piece(chunk_no, cuts.len(), range, slice);
            let no_fb: Vec<String> = Vec::new();
            let pf = model::with_part(&frame, attempt, &no_fb, &input, chunk_no as u32);
            let system = model::system_message_with_json_hint(&mut runner, true, &pf, &said)
                .map_err(|f| anyhow::anyhow!("prompt hook failed: {}", f.why))?;
            let mut user = format!("Text (part {chunk_no} of {}):\n{slice}", cuts.len());
            feedback_tail(&mut user, frame.feedback);
            let combined = format_combined(&system, &user);
            chunks.push(ManualChunkPrompt {
                index: chunk_no,
                of: cuts.len(),
                char_count: slice.chars().count(),
                system,
                user,
                combined,
            });
        }
        return Ok(ManualPromptResponse {
            chapter_id: chapter.to_string(),
            step: step.to_string(),
            part_job: false,
            parts: Vec::new(),
            selected_part: None,
            chunked: true,
            default_chunks,
            can_combine_single,
            single_chunk: effective_single,
            chunks,
        });
    }

    let system = model::system_message_with_json_hint(&mut runner, true, &frame, &said)
        .map_err(|f| anyhow::anyhow!("prompt hook failed: {}", f.why))?;
    let mut user = if d.part_job {
        part::user_message(step, &mapped, frame.feedback)?
    } else if step == StepId::DigestBible {
        bible::user_message(chapter, &mapped)?
    } else if step == StepId::DigestSound {
        sound::user_message(chapter, &mapped)?
    } else {
        bail!("unsupported manual step {step}");
    };
    if !d.part_job {
        feedback_tail(&mut user, frame.feedback);
    }
    let combined = format_combined(&system, &user);
    let char_count = user.chars().count();
    Ok(ManualPromptResponse {
        chapter_id: chapter.to_string(),
        step: step.to_string(),
        part_job: d.part_job,
        parts: parts_list,
        selected_part,
        chunked: false,
        default_chunks: 1,
        can_combine_single: false,
        single_chunk: true,
        chunks: vec![ManualChunkPrompt {
            index: 1,
            of: 1,
            char_count,
            system,
            user,
            combined,
        }],
    })
}

/// Validates manually pasted JSON answer(s) through `post`, `gate`, contract
/// shaping, and invariants, then commits the accepted artifact(s) to the ledger.
pub fn manual_submit(
    ws: &mut Workspace,
    chain: &Chain,
    chapter: ChapterId,
    step: StepId,
    requested_part: Option<u16>,
    single_chunk: bool,
    answers: &[String],
) -> Result<ManualSubmitResponse> {
    ensure_model_step(step)?;
    let d = decl(step);
    let unit = if d.part_job {
        let Some(index) = requested_part else {
            bail!("{step} requires a part number");
        };
        Unit::Part {
            id: PartId { chapter, index },
        }
    } else {
        Unit::Chapter { id: chapter }
    };

    let laid = match lay(ws, chain, &unit, step)? {
        Laying::Ready(laid) => laid,
        Laying::Waiting => bail!("{step} on {unit} is waiting for upstream artifacts"),
        Laying::Unavailable => bail!("{step} is unavailable in this build"),
        Laying::Skipped(why) => bail!("{step} is skipped for this chapter: {why}"),
    };

    let prior = ws.ledger().attempts(laid.writes, &unit, step, &laid.key);
    let attempt = prior + 1;
    let feedback = laid.feedback.clone();

    let mut runner = Runner::new(ws, chain)?;
    let said: SaidBy = Rc::new(RefCell::new(Said::default()));
    let base_frame = Frame {
        step,
        unit: &unit,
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
    let mapped = runner
        .maps(&base_frame, Hook::Pre, laid.input.clone(), &said)
        .map_err(|f| anyhow::anyhow!("pre hook failed: {}", f.why))?;
    let frame = Frame {
        input: &mapped,
        ..base_frame
    };

    if d.parts && !d.part_job {
        let Some(text) = parts::text_of(&mapped) else {
            bail!("{step} has no text in its input");
        };
        let (cuts, _, _) = resolve_chunks(&mut runner, &frame, &text, single_chunk, &said)?;
        if answers.len() != cuts.len() {
            bail!(
                "expected {} chunk answer(s), got {}",
                cuts.len(),
                answers.len()
            );
        }
        let mut accepted: Vec<(Range<usize>, Value)> = Vec::with_capacity(cuts.len());
        let mut warnings: Vec<Value> = Vec::new();
        for (at, (range, raw_text)) in cuts.iter().zip(answers.iter()).enumerate() {
            let chunk_no = at + 1;
            let raw_json = decode_content(raw_text, "none").ok_or_else(|| {
                anyhow::anyhow!(
                    "chunk {chunk_no}/{}: pasted answer is not valid JSON",
                    cuts.len()
                )
            })?;
            let input = model::piece(chunk_no, cuts.len(), range, &text[range.clone()]);
            let no_fb: Vec<String> = Vec::new();
            let pf = model::with_part(&frame, attempt, &no_fb, &input, chunk_no as u32);
            let output = runner
                .maps(&pf, Hook::Post, raw_json, &said)
                .map_err(|f| anyhow::anyhow!("chunk {chunk_no}/{}: post hook failed: {}", cuts.len(), f.why))?;
            if !output.is_object() {
                bail!("chunk {chunk_no}/{}: answer must be a JSON object", cuts.len());
            }
            let mut more = Vec::new();
            let verdict = runner
                .gate(&pf, &output, &said, &mut more)
                .map_err(|f| anyhow::anyhow!("chunk {chunk_no}/{}: gate hook failed: {}", cuts.len(), f.why))?;
            if verdict.action != Action::Next {
                let reason = verdict
                    .feedback
                    .or(verdict.why)
                    .unwrap_or_else(|| format!("verdict {:?}", verdict.action));
                bail!("chunk {chunk_no}/{}: refused by gate: {reason}", cuts.len());
            }
            warnings.extend(more);
            accepted.push((range.clone(), output));
        }

        let joined = model::join(frame.writes, chapter, runner.ws.settings(), &mapped, &accepted)
            .map_err(|why| anyhow::anyhow!("failed to join chunks: {why}"))?;
        warnings.extend(said.borrow().warnings.iter().cloned());

        if d.writes_parts {
            let elements = joined
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("expected array of {} parts", frame.writes))?;
            let mut parts_out = Vec::with_capacity(elements.len());
            for (at, elem) in elements.iter().enumerate() {
                let shaped_val = shaped(frame.writes, elem)
                    .map_err(|why| anyhow::anyhow!("part {}: contract {}: {why}", at + 1, frame.writes))?;
                let part_unit = Unit::Part {
                    id: PartId {
                        chapter,
                        index: at as u16 + 1,
                    },
                };
                crate::invariants::check(
                    runner.ws,
                    frame.step,
                    &part_unit,
                    &shaped_val,
                    runner.chain,
                    &mapped,
                )
                .map_err(|why| anyhow::anyhow!("part {}: invariant failed: {why}", at + 1))?;
                parts_out.push((at + 1, shaped_val));
            }
            model::keep_parts(&mut runner, &frame, Status::Accepted, &parts_out, warnings.clone())?;
        } else {
            let shaped_val = shaped(frame.writes, &joined)
                .map_err(|why| anyhow::anyhow!("contract {}: {why}", frame.writes))?;
            crate::invariants::check(
                runner.ws,
                frame.step,
                frame.unit,
                &shaped_val,
                runner.chain,
                &mapped,
            )
            .map_err(|why| anyhow::anyhow!("invariant failed: {why}"))?;
            runner.keep(&frame, Status::Accepted, &shaped_val, warnings.clone())?;
        }
        return Ok(ManualSubmitResponse {
            ok: true,
            step: step.to_string(),
            unit: unit.to_string(),
            contract: frame.writes.to_owned(),
            warnings,
        });
    }

    // Single-answer steps: part-job (`digest.attribution`, `digest.staging`), `digest.bible`, `digest.sound`.
    if answers.len() != 1 {
        bail!("expected 1 answer, got {}", answers.len());
    }
    let raw_json = decode_content(&answers[0], "none")
        .ok_or_else(|| anyhow::anyhow!("pasted answer is not valid JSON"))?;
    let output = runner
        .maps(&frame, Hook::Post, raw_json, &said)
        .map_err(|f| anyhow::anyhow!("post hook failed: {}", f.why))?;
    let mut warnings = Vec::new();
    let verdict = runner
        .gate(&frame, &output, &said, &mut warnings)
        .map_err(|f| anyhow::anyhow!("gate hook failed: {}", f.why))?;
    if verdict.action != Action::Next {
        let reason = verdict
            .feedback
            .or(verdict.why)
            .unwrap_or_else(|| format!("verdict {:?}", verdict.action));
        bail!("refused by gate: {reason}");
    }
    warnings.extend(said.borrow().warnings.iter().cloned());

    if step == StepId::DigestBible {
        let change = crate::bible::settle(runner.ws, runner.chain, chapter, &output)
            .map_err(|why| anyhow::anyhow!("bible settlement failed: {why}"))?;
        let val = serde_json::to_value(&change)?;
        let shaped_val = shaped("BibleChange", &val)
            .map_err(|why| anyhow::anyhow!("contract BibleChange: {why}"))?;
        crate::invariants::check(
            runner.ws,
            frame.step,
            frame.unit,
            &shaped_val,
            runner.chain,
            &mapped,
        )
        .map_err(|why| anyhow::anyhow!("invariant failed: {why}"))?;
        runner.keep(&frame, Status::Accepted, &shaped_val, warnings.clone())?;
        crate::bible::absorb(runner.ws, &change)?;
    } else if step == StepId::DigestSound {
        let shaped_val = shaped("SoundCues", &output)
            .map_err(|why| anyhow::anyhow!("contract SoundCues: {why}"))?;
        let cues: SoundCues = serde_json::from_value(shaped_val.clone())
            .map_err(|e| anyhow::anyhow!("not a SoundCues: {e}"))?;
        if cues.chapter != chapter {
            bail!("SoundCues names chapter {}, not {chapter}", cues.chapter);
        }
        let lines = sound::line_ids(&mapped)?;
        let bad: Vec<String> = cues
            .cues
            .iter()
            .enumerate()
            .filter_map(|(at, cue)| {
                runner
                    .chain
                    .sounds()
                    .cue_problem(cue, Some(&lines))
                    .map(|why| format!("{}: {why}", sound::cue_label(at + 1, cue)))
            })
            .collect();
        if !bad.is_empty() {
            bail!("invalid sound cue(s): {}", bad.join("; "));
        }
        crate::invariants::check(
            runner.ws,
            frame.step,
            frame.unit,
            &shaped_val,
            runner.chain,
            &mapped,
        )
        .map_err(|why| anyhow::anyhow!("invariant failed: {why}"))?;
        runner.keep(&frame, Status::Accepted, &shaped_val, warnings.clone())?;
    } else {
        // `digest.attribution` / `digest.staging`
        let shaped_val = shaped(frame.writes, &output)
            .map_err(|why| anyhow::anyhow!("contract {}: {why}", frame.writes))?;
        crate::invariants::check(
            runner.ws,
            frame.step,
            frame.unit,
            &shaped_val,
            runner.chain,
            &mapped,
        )
        .map_err(|why| anyhow::anyhow!("invariant failed: {why}"))?;
        runner.keep(&frame, Status::Accepted, &shaped_val, warnings.clone())?;
    }

    Ok(ManualSubmitResponse {
        ok: true,
        step: step.to_string(),
        unit: unit.to_string(),
        contract: frame.writes.to_owned(),
        warnings,
    })
}
