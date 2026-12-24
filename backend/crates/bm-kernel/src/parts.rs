//! Sizing a chapter's text into parts that fit one call (spec §16).

use std::collections::BTreeMap;
use std::ops::Range;

use serde_json::Value;

use crate::chain::Chain;
use crate::ids::{ChapterId, PartId, Unit};
use crate::ledger::{ArtifactRecord, LogKind, Status};
use crate::provider::{CallSpec, Provider};
use crate::settings::Settings;
use crate::steps::StepId;
use crate::workspace::Workspace;

/// Cuts a text into parts that fit one call (spec §16).
pub fn cut(text: &str, part_chars: usize) -> Vec<Range<usize>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let mut sentences: Vec<Range<usize>> = Vec::new();
    let mut start: Option<usize> = None;
    let mut quote: Option<char> = None;
    let mut i = 0;
    let end_at = |at: usize, ch: char| at + ch.len_utf8();
    while i < n {
        let (at, c) = chars[i];
        if c == '\n' || c == '\r' {
            if let Some(s) = start.take() {
                sentences.push(s..at);
            }
            i += 1;
            continue;
        }
        if quote.is_none() && is_end_mark(c) {
            let mut j = i + 1;
            while j < n && is_closer(chars[j].1) {
                j += 1;
            }
            let after = chars.get(j).map(|(_, ch)| *ch);
            if after.is_none_or(|ch| ch.is_whitespace()) {
                if let Some(s) = start.take() {
                    let last = if j > i + 1 { chars[j - 1] } else { (at, c) };
                    sentences.push(s..end_at(last.0, last.1));
                }
                i = j;
                continue;
            }
        }
        if let Some(close) = quote {
            if c == close {
                quote = None;
                if let Some((_, prev)) = chars[..i].iter().rev().find(|(_, ch)| !ch.is_whitespace())
                {
                    let after = chars.get(i + 1).map(|(_, ch)| *ch);
                    if is_end_mark(*prev) && after.is_none_or(|ch| ch.is_whitespace()) {
                        if let Some(s) = start.take() {
                            sentences.push(s..end_at(at, c));
                        }
                        i += 1;
                        continue;
                    }
                }
            }
        } else if let Some(close) = opener(c) {
            quote = Some(close);
        }
        if !c.is_whitespace() && start.is_none() {
            start = Some(at);
        }
        i += 1;
    }
    if let Some(s) = start {
        let end = text.trim_end().len();
        if end > s {
            sentences.push(s..end);
        }
    }
    let mut parts: Vec<Range<usize>> = Vec::new();
    let mut current: Option<Range<usize>> = None;
    for sentence in sentences {
        match &mut current {
            Some(part) if text[part.start..sentence.end].chars().count() <= part_chars => {
                part.end = sentence.end;
            }
            Some(part) => {
                parts.push(part.clone());
                current = Some(sentence);
            }
            None => current = Some(sentence),
        }
    }
    if let Some(part) = current {
        parts.push(part);
    }
    parts
}

/// How many characters a part may hold.
pub fn part_chars(
    settings: &Settings,
    provider: Option<&Provider>,
    spec: &CallSpec,
    fixed: usize,
) -> usize {
    if let Some(n) = settings.get("digest.part_chars").and_then(Value::as_u64) {
        return n as usize;
    }
    let Some(provider) = provider else {
        return 6000;
    };
    let number = |path: &str| settings.get(path).and_then(Value::as_u64);
    let window = number("context.window").unwrap_or(provider.capabilities.context) as usize;
    let reserve_out = number("context.reserve_out").unwrap_or(spec.max_out as u64) as usize;
    let reserve_reasoning =
        number("context.reserve_reasoning").unwrap_or(spec.reasoning as u64) as usize;
    let tokens = window
        .saturating_sub(reserve_out)
        .saturating_sub(reserve_reasoning);
    (tokens.saturating_mul(3).saturating_sub(fixed)).max(500)
}

/// The current `PreparedPart` units of a chapter, in part order.
pub(crate) struct CurrentParts {
    ids: Vec<PartId>,
    complete: bool,
}

impl CurrentParts {
    pub(crate) fn ids(&self) -> &[PartId] {
        &self.ids
    }

    /// All current parts, when there are no gaps before the cut ends.
    pub(crate) fn all(&self) -> Option<&[PartId]> {
        self.complete.then_some(&self.ids)
    }
}

/// One helper owns which parts are current: a shorter recut drops the older
/// parts above the new cut.
pub(crate) fn current_parts(ws: &Workspace, chain: &Chain, chapter: ChapterId) -> CurrentParts {
    let ledger = ws.ledger();
    let mut latest: BTreeMap<u16, (usize, &ArtifactRecord)> = BTreeMap::new();
    for (at, event) in ledger.events().iter().enumerate() {
        let LogKind::Artifact { record } = &event.kind else {
            continue;
        };
        if record.contract != "PreparedPart" || record.status != Status::Accepted {
            continue;
        }
        let Unit::Part { id } = record.unit else {
            continue;
        };
        if id.chapter != chapter {
            continue;
        }
        if record
            .step
            .is_some_and(|step| ledger.redone(at, &record.unit, step))
        {
            continue;
        }
        latest.insert(id.index, (at, record));
    }
    let unit = Unit::Chapter { id: chapter };
    let expected = if chain.provider().is_some() {
        match crate::runner::lay(ws, chain, &unit, StepId::DigestPrepare) {
            Ok(crate::runner::Laying::Ready(laid)) => laid.part_count.map(|count| (laid, count)),
            _ => None,
        }
    } else {
        None
    };
    let newest = latest
        .iter()
        .max_by_key(|(_, (at, _))| *at)
        .map(|(index, (_, record))| (*index, *record));
    let (candidates, want): (Vec<u16>, usize) = if let Some((laid, count)) = expected {
        let cap = u16::try_from(count).unwrap_or(u16::MAX);
        let candidates = (1..=cap)
            .filter(|index| {
                latest.get(index).is_some_and(|(_, record)| {
                    record.implementation.is_none()
                        || crate::runner::record_current(ws, StepId::DigestPrepare, record, &laid)
                })
            })
            .collect();
        (candidates, count)
    } else if let Some((index, newest)) = newest {
        if newest.implementation.is_some() {
            let candidates: Vec<u16> = latest
                .iter()
                .filter(|(_, (_, record))| {
                    record.implementation.is_some() && record.key == newest.key
                })
                .map(|(index, _)| *index)
                .collect();
            let want = candidates.last().copied().unwrap_or(0) as usize;
            (candidates, want)
        } else {
            let candidates = (1..=index)
                .filter(|index| latest.contains_key(index))
                .collect();
            (candidates, index as usize)
        }
    } else {
        (Vec::new(), 0)
    };
    let mut ids = Vec::new();
    for (next, index) in (1u16..).zip(candidates) {
        if index != next {
            break;
        }
        ids.push(PartId { chapter, index });
    }
    let complete = !ids.is_empty() && ids.len() == want;
    CurrentParts { ids, complete }
}

/// The text a step cuts: its input's `paragraphs` joined with a newline,
/// or its `joined`.
pub fn text_of(input: &Value) -> Option<String> {
    if let Some(list) = input.get("paragraphs").and_then(Value::as_array) {
        if list.iter().all(Value::is_string) {
            let lines: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
            return Some(lines.join("\n"));
        }
    }
    input
        .get("joined")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn is_end_mark(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

fn is_closer(c: char) -> bool {
    matches!(c, '”' | '"' | '’' | '\'' | '»' | ')' | ']')
}

fn opener(c: char) -> Option<char> {
    match c {
        '“' => Some('”'),
        '"' => Some('"'),
        '‘' => Some('’'),
        '\'' => Some('\''),
        '«' => Some('»'),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
