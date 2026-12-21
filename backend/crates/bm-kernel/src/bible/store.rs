//! Stored bible state: live changes, rebuild and absorb.

use super::*;
use anyhow::Result;

use crate::book::Book;
use crate::ids::Unit;
use crate::workspace::Workspace;

/// The live change sets of the book, in reading order.
pub fn live_changes(ws: &Workspace, book: &Book) -> Result<Vec<BibleChange>> {
    let mut changes = Vec::new();
    for chapter in book.chapters() {
        let Some(record) = ws
            .ledger()
            .current("BibleChange", &Unit::Chapter { id: chapter })
        else {
            continue;
        };
        changes.push(ws.store().get_json(&record.hash)?);
    }
    Ok(changes)
}

/// The current full bible of the workspace.
pub fn current(ws: &Workspace) -> Result<Bible> {
    match ws.ledger().current("Bible", &Unit::Book) {
        Some(record) => ws.store().get_json(&record.hash),
        None => Ok(Bible::empty()),
    }
}

/// Folds the live changes into the stored `Bible`; bumps the version when
/// the content changes.
pub fn rebuild(ws: &mut Workspace) -> Result<Bible> {
    let old = current(ws)?;
    let book = ws.tree()?;
    let changes = live_changes(ws, &book)?;
    let mut next = Bible::replay(&changes, old.version, &book);
    next.version = old.version;
    if next == old {
        return Ok(old);
    }
    next.version = old.version + 1;
    ws.put(&Unit::Book, &next)?;
    Ok(next)
}

/// Applies one accepted change set to the stored bible.
pub fn absorb(ws: &mut Workspace, change: &BibleChange) -> Result<()> {
    let old = current(ws)?;
    let book = ws.tree()?;
    let mut changes = live_changes(ws, &book)?;
    if let Some(found) = changes
        .iter_mut()
        .find(|live| live.chapter == change.chapter)
    {
        *found = change.clone();
    } else {
        changes.push(change.clone());
    }
    let mut next = Bible::replay(&changes, old.version, &book);
    next.version = old.version;
    if next == old {
        return Ok(());
    }
    next.version = old.version + 1;
    ws.put(&Unit::Book, &next)?;
    Ok(())
}
