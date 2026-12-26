//! The locked checks on accepted artifacts that this slice adds (spec §6).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::bible::{active_name, Bible};
use crate::chain::Chain;
use crate::contracts::{
    Anchor, Attribution, Cast, Cue, Event, EventType, Line, LinePos, PreparedPart, Script,
    SoundCues, StagedPart, Take, TakeMark, TakeSpec,
};
use crate::ids::{EventId, LineId, Speaker, Unit};
use crate::steps::StepId;
use crate::workspace::Workspace;

/// Checks the invariants of `step`'s contract on `unit`.
pub(crate) fn check(
    ws: &Workspace,
    step: StepId,
    unit: &Unit,
    value: &Value,
    chain: &Chain,
    input: &Value,
) -> Result<(), String> {
    match step {
        StepId::DigestAttribution => check_attribution(ws, unit, value, chain),
        StepId::DigestStaging => check_staged(ws, unit, value, chain),
        StepId::DigestSound => check_sound_cues(unit, value, chain, input),
        StepId::DigestAssemble => check_script(ws, unit, value, input, chain),
        StepId::RenderCast => check_cast(ws, unit, value, chain, input),
        StepId::RenderLines => check_take_spec(ws, unit, value, chain, input),
        StepId::RenderSpeak => check_take(ws, unit, value, chain, input),
        StepId::MergeMix => crate::mix::check_audio(ws, unit, value, chain, input),
        _ => Ok(()),
    }
}

fn current_json(ws: &Workspace, contract: &str, unit: &Unit) -> Result<Value, String> {
    let record = ws
        .ledger()
        .current(contract, unit)
        .ok_or_else(|| format!("no {contract} for {unit}"))?;
    ws.store()
        .get_json(&record.hash)
        .map_err(|e| format!("{e:#}"))
}

fn prepared(ws: &Workspace, unit: &Unit) -> Result<PreparedPart, String> {
    serde_json::from_value(current_json(ws, "PreparedPart", unit)?)
        .map_err(|e| format!("not a PreparedPart: {e}"))
}

fn snapshot(ws: &Workspace, chapter: crate::ids::ChapterId) -> Result<Bible, String> {
    let book = ws.tree().map_err(|e| format!("{e:#}"))?;
    let bible = crate::bible::current(ws).map_err(|e| format!("{e:#}"))?;
    Ok(bible.as_of(&book, Some(chapter)))
}

fn whole_word(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    haystack.match_indices(needle).any(|(at, _)| {
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}


mod parts;
mod render;
mod script;

use parts::*;
use render::*;
use script::*;

fn check_role(event: &Event, speaker: Speaker, is_thought: bool) -> Result<(), String> {
    let source = event.id;
    if is_thought && matches!(speaker, Speaker::Narrator) {
        return Err(format!("dialogue or thought event {source} is Narrator"));
    }
    match event.kind {
        EventType::Narration if !is_thought && !matches!(speaker, Speaker::Narrator) => {
            Err(format!("narration event {source} is not Narrator"))
        }
        EventType::Dialogue | EventType::Thought if matches!(speaker, Speaker::Narrator) => {
            Err(format!("dialogue or thought event {source} is Narrator"))
        }
        _ => Ok(()),
    }
}

fn check_tokens(line: &Line) -> Result<(), String> {
    let chars: Vec<char> = line.text.chars().collect();
    for token in &line.tokens {
        if token.class.trim().is_empty() || token.reason.trim().is_empty() {
            return Err(format!(
                "line {} has a token without class or reason",
                line.id
            ));
        }
        if token.start >= token.end || token.end > chars.len() {
            return Err(format!("line {} has a token span out of range", line.id));
        }
        let phrase: String = chars[token.start..token.end].iter().collect();
        if phrase != token.phrase {
            return Err(format!(
                "line {} token phrase {:?} is not at {}..{}",
                line.id, token.phrase, token.start, token.end
            ));
        }
    }
    for (at, token) in line.tokens.iter().enumerate() {
        for other in &line.tokens[at + 1..] {
            if token.start < other.end && other.start < token.end {
                return Err(format!("line {} has overlapping tokens", line.id));
            }
        }
    }
    Ok(())
}

fn check_cues(
    chain: &Chain,
    cues: &[Cue],
    lines: &BTreeMap<LineId, usize>,
) -> Result<(), String> {
    let ids: BTreeSet<LineId> = lines.keys().copied().collect();
    for (at, cue) in cues.iter().enumerate() {
        if let Some(why) = chain.sounds().cue_problem(cue, Some(&ids)) {
            return Err(format!("cue {} {why}", at + 1));
        }
        if let Anchor::Line {
            line,
            pos: LinePos::Offset(offset),
        } = cue.anchor
        {
            let len = lines.get(&line).copied().unwrap_or(0);
            if offset == 0 || offset >= len {
                return Err(format!(
                    "cue {} offset {offset} is not inside line {line}",
                    at + 1
                ));
            }
        }
    }
    Ok(())
}
