//! Reading-order range resolution and crawl-ahead backpressure.

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::book::Book;
use crate::ids::{ChapterId, Unit};
use crate::steps::{Stage, StepId};
use crate::workspace::Workspace;

/// Chapters of a plan's range in reading order and their first 1-based
/// ordinal. Both `settings.range` and the explicit first/last bound it.
pub(super) fn range(
    ws: &Workspace,
    book: &Book,
    first: Option<&str>,
    last: Option<&str>,
) -> Result<(Vec<ChapterId>, u32)> {
    let all = book.chapters();
    if all.is_empty() {
        // A named chapter is still checked against the empty book.
        if let Some(text) = first.or(last) {
            ws.chapter(text)
                .with_context(|| format!("chapter {text} is not in the book"))?;
        }
        return Ok((Vec::new(), 0));
    }
    let place = |text: &str| -> Result<usize> {
        let id = ws
            .chapter(text)
            .with_context(|| format!("chapter {text} is not in the book"))?;
        all.iter()
            .position(|chapter| *chapter == id)
            .with_context(|| format!("chapter {text} is not in the book"))
    };
    let explicit_from = first.map(place).transpose()?;
    let explicit_to = last.map(place).transpose()?;
    check_order(explicit_from, explicit_to)?;
    let settings_from = setting_place(ws, "range.first", &place)?;
    let settings_to = setting_place(ws, "range.last", &place)?;
    check_order(settings_from, settings_to)?;
    let from = [explicit_from, settings_from]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0);
    let to = [explicit_to, settings_to]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(all.len() - 1);
    if from > to {
        return Ok((Vec::new(), 0));
    }
    Ok((all[from..=to].to_vec(), from as u32 + 1))
}

fn check_order(from: Option<usize>, to: Option<usize>) -> Result<()> {
    if let (Some(from), Some(to)) = (from, to) {
        if from > to {
            bail!("the first chapter of a range comes before the last");
        }
    }
    Ok(())
}

fn setting_place(
    ws: &Workspace,
    path: &str,
    place: &impl Fn(&str) -> Result<usize>,
) -> Result<Option<usize>> {
    let value = match ws.settings().get(path) {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    match value {
        Value::Number(number) => {
            let place_no = number
                .as_u64()
                .filter(|n| *n >= 1)
                .with_context(|| format!("settings {path} must be a chapter place from 1"))?;
            Ok(Some(place(&place_no.to_string())?))
        }
        Value::String(text) if text.trim().is_empty() => Ok(None),
        Value::String(text) => Ok(Some(place(text)?)),
        _ => bail!("settings {path} must be a chapter place or null"),
    }
}

/// How many chapters past the mixed watermark may start crawling or digesting.
/// Missing means the default (5); null or 0 is unlimited.
pub(super) fn max_ahead(ws: &Workspace) -> Option<usize> {
    match ws.settings().get("crawl.max_ahead") {
        None => Some(5),
        Some(Value::Null) => None,
        Some(Value::Number(number)) => match number.as_u64() {
            Some(0) => None,
            Some(n) => Some(n as usize),
            None => Some(5),
        },
        Some(Value::String(text)) => match text.trim().parse::<usize>() {
            Ok(0) => None,
            Ok(n) => Some(n),
            Err(_) => Some(5),
        },
        Some(_) => Some(5),
    }
}

/// Steps held behind the crawl-ahead gate. Render and merge are never gated.
pub(super) fn gated(step: StepId) -> bool {
    matches!(
        step,
        StepId::CrawlFetch | StepId::CrawlExtract | StepId::CrawlClean
    ) || step.stage() == Stage::Digest
}

pub(super) fn allows(step: StepId, ordinal: u32, cutoff: usize) -> bool {
    !gated(step) || ordinal as usize <= cutoff
}

fn mixed(ws: &Workspace, chapter: ChapterId) -> bool {
    ws.ledger()
        .current("ChapterAudio", &Unit::Chapter { id: chapter })
        .is_some()
}

/// The highest ordinal in the contiguous mixed prefix of `chapters`, or one
/// less than the first ordinal when none of them is mixed yet.
pub(super) fn watermark(ws: &Workspace, book: &Book, chapters: &[ChapterId]) -> Result<usize> {
    let all = book.chapters();
    let mut watermark = 0usize;
    for (at, chapter) in chapters.iter().enumerate() {
        let ordinal = all
            .iter()
            .position(|id| id == chapter)
            .map(|place| place + 1)
            .with_context(|| format!("chapter {chapter} is not in the book"))?;
        if at == 0 {
            watermark = ordinal.saturating_sub(1);
        }
        if mixed(ws, *chapter) {
            watermark = ordinal;
        } else {
            break;
        }
    }
    Ok(watermark)
}

/// Highest eligible ordinal for gated steps; `usize::MAX` when unlimited or
/// when retrying one named chapter explicitly.
pub(super) fn cutoff(
    ws: &Workspace,
    book: &Book,
    chapters: &[ChapterId],
    retry: bool,
) -> Result<usize> {
    if retry {
        return Ok(usize::MAX);
    }
    let Some(ahead) = max_ahead(ws) else {
        return Ok(usize::MAX);
    };
    Ok(watermark(ws, book, chapters)?.saturating_add(ahead))
}
