//! Entities named by each part's text.

use super::fold::{active_at, reading_order};
use super::*;
use anyhow::Result;

use crate::chain::Chain;
use crate::contracts::PreparedPart;
use crate::ids::Unit;
use crate::workspace::Workspace;

/// The PreparedParts of a chapter, in part order.
fn prepared_parts(ws: &Workspace, chain: &Chain, chapter: ChapterId) -> Result<Vec<PreparedPart>> {
    let current = crate::parts::current_parts(ws, chain, chapter);
    let mut parts = Vec::new();
    for id in current.ids() {
        let unit = Unit::Part { id: *id };
        let Some(record) = ws.ledger().current("PreparedPart", &unit) else {
            continue;
        };
        parts.push(ws.store().get_json(&record.hash)?);
    }
    Ok(parts)
}

pub(super) fn normalize(chain: &Chain, text: &str) -> std::result::Result<String, String> {
    chain.normalize(text).map_err(|e| format!("{e:#}"))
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

/// Records which entities each part of the chapter names.
pub fn mentions(
    ws: &Workspace,
    chain: &Chain,
    chapter: ChapterId,
    bible: &Bible,
) -> std::result::Result<Vec<PartMentions>, String> {
    let book = ws.tree().map_err(|e| format!("{e:#}"))?;
    let order = reading_order(&book);
    let parts = prepared_parts(ws, chain, chapter).map_err(|e| format!("{e:#}"))?;
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let text: String = part
            .events
            .iter()
            .map(|event| event.text.as_str())
            .collect();
        let text = normalize(chain, &text)?;
        let mut named = Vec::new();
        for entity in &bible.entities {
            if !entity
                .names
                .iter()
                .any(|name| active_at(&order, chapter, name))
            {
                continue;
            }
            let mut found = false;
            for name in &entity.names {
                if name.kind == NameKind::Description {
                    continue;
                }
                if !active_at(&order, chapter, name) {
                    continue;
                }
                let needle = normalize(chain, &name.text)?;
                if whole_word(&text, &needle) {
                    found = true;
                    break;
                }
            }
            if found {
                named.push(entity.id);
            }
        }
        out.push(PartMentions {
            part: part.id,
            entities: named,
        });
    }
    Ok(out)
}
