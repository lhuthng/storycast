//! Settling a model's draft change set into a BibleChange.

use super::mentions::normalize;
use super::*;
use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

use crate::chain::Chain;
use crate::workspace::Workspace;

#[derive(Deserialize)]
struct RawChange {
    #[serde(default)]
    entities: Vec<RawEntity>,
    #[serde(default)]
    glossary: Vec<RawGlossary>,
    #[serde(default)]
    progress: Option<RawProgress>,
    #[serde(default)]
    by: Option<EditBy>,
}

#[derive(Deserialize)]
struct RawProgress {
    summary: String,
    #[serde(default)]
    present: Vec<String>,
    #[serde(default)]
    place: Option<String>,
}

#[derive(Deserialize)]
struct RawEntity {
    #[serde(default, rename = "ref")]
    reference: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    kind: Option<EntityKind>,
    #[serde(default)]
    names: Vec<NameChange>,
    #[serde(default)]
    state: Vec<StateChange>,
    #[serde(default)]
    hints: Vec<HintChange>,
    #[serde(default)]
    by: Option<EditBy>,
}

#[derive(Deserialize)]
struct RawGlossary {
    term: String,
    #[serde(default)]
    say_as: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    by: Option<EditBy>,
}

fn max_used(ws: &Workspace) -> Result<u64> {
    let mut max = 0u64;
    for event in ws.ledger().events() {
        let crate::ledger::LogKind::Artifact { record } = &event.kind else {
            continue;
        };
        if record.contract != "BibleChange" || record.status != crate::ledger::Status::Accepted {
            continue;
        }
        let Ok(value) = ws.store().get_json::<Value>(&record.hash) else {
            continue;
        };
        if let Some(list) = value.get("entities").and_then(Value::as_array) {
            for entity in list {
                if let Some(id) = entity.get("id").and_then(Value::as_str) {
                    if let Ok(id) = id.parse::<EntityId>() {
                        max = max.max(id.0);
                    }
                }
            }
        }
    }
    Ok(max)
}

/// Resolves a draft's refs, applies the settlement rules, checks Names and
/// fills the part mentions.
pub fn settle(
    ws: &Workspace,
    chain: &Chain,
    chapter: ChapterId,
    draft: &Value,
) -> std::result::Result<BibleChange, String> {
    let raw: RawChange =
        serde_json::from_value(draft.clone()).map_err(|e| format!("not a BibleChange: {e}"))?;
    let current = current(ws).map_err(|e| format!("{e:#}"))?;
    let book = ws.tree().map_err(|e| format!("{e:#}"))?;
    let top_by = raw.by.unwrap_or(EditBy::Model);
    let resolve_norm = |text: &str| normalize(chain, text);
    let mut used = max_used(ws).map_err(|e| format!("{e:#}"))?;
    let mut refs: HashMap<String, EntityId> = HashMap::new();
    let mut seen_ids: HashSet<EntityId> = HashSet::new();
    let mut entities = Vec::with_capacity(raw.entities.len());
    for re in raw.entities {
        let by = re.by.unwrap_or(top_by);
        let proposed: Vec<&NameChange> = re
            .names
            .iter()
            .filter(|name| name.kind != NameKind::Description)
            .collect();
        let id = if let Some(id_text) = re.id.as_deref().or_else(|| {
            re.reference
                .as_deref()
                .filter(|text| text.starts_with("E-"))
        }) {
            let id = id_text
                .parse::<EntityId>()
                .map_err(|_| format!("not an entity id: {id_text}"))?;
            if !current.entities.iter().any(|entity| entity.id == id) {
                return Err(format!("unknown entity id {id}"));
            }
            id
        } else if let Some(reference) = &re.reference {
            let Some(key) = reference.strip_prefix("new:") else {
                return Err(format!(
                    "a ref is \"E-n\" or \"new:<key>\", not {reference:?}"
                ));
            };
            if key.is_empty() {
                return Err("a new ref needs a key".to_owned());
            }
            if let Some(id) = refs.get(key) {
                *id
            } else {
                let mut joined = None;
                'join: for entity in &current.entities {
                    for name in &entity.names {
                        if name.kind == NameKind::Description {
                            continue;
                        }
                        let existing = resolve_norm(&name.text)?;
                        for proposal in &proposed {
                            if resolve_norm(&proposal.text)? == existing {
                                joined = Some(entity.id);
                                break 'join;
                            }
                        }
                    }
                }
                let id = match joined {
                    Some(id) => id,
                    None => {
                        used += 1;
                        EntityId(used)
                    }
                };
                refs.insert(key.to_owned(), id);
                id
            }
        } else {
            return Err("an entity needs a ref".to_owned());
        };
        if !seen_ids.insert(id) {
            return Err(format!("entity {id} appears twice in one change"));
        }
        let existing = current.entities.iter().find(|entity| entity.id == id);
        let kind = re
            .kind
            .or_else(|| existing.map(|entity| entity.kind))
            .ok_or_else(|| format!("new entity {id} needs a kind"))?;
        let mut old_you_norm = None;
        if by == EditBy::Model {
            if let Some(existing) = existing {
                let old_primary = existing.names.iter().find(|name| name.primary);
                if let Some(old) = old_primary {
                    if old.by == EditBy::You {
                        let old_norm = resolve_norm(&old.text)?;
                        let mut demotes = false;
                        for name in &proposed {
                            if name.kind == NameKind::Real && resolve_norm(&name.text)? != old_norm
                            {
                                demotes = true;
                            }
                        }
                        if demotes {
                            return Err("confirmed: A name you confirmed stays.".to_owned());
                        }
                        old_you_norm = Some(old_norm);
                    }
                }
                for hint in &re.hints {
                    if let Some(old) = existing.hints.iter().find(|old| old.field == hint.field) {
                        if old.confirmed && (old.values != hint.values || old.avoid != hint.avoid) {
                            return Err("confirmed: A name you confirmed stays.".to_owned());
                        }
                    }
                }
                for name in &proposed {
                    let norm = resolve_norm(&name.text)?;
                    for other in &current.entities {
                        if other.id == id {
                            continue;
                        }
                        for held in &other.names {
                            if held.by == EditBy::You
                                && held.kind != NameKind::Description
                                && held.until.is_none()
                                && resolve_norm(&held.text)? == norm
                            {
                                return Err("confirmed: A name you confirmed stays.".to_owned());
                            }
                        }
                    }
                }
            }
        }
        let names = if let Some(old_norm) = old_you_norm {
            let mut kept = Vec::with_capacity(re.names.len());
            for name in re.names {
                if name.kind == NameKind::Real && resolve_norm(&name.text)? == old_norm {
                    continue;
                }
                kept.push(name);
            }
            kept
        } else {
            re.names
        };
        entities.push(EntityChange {
            id,
            kind,
            names,
            state: re.state,
            hints: re.hints,
            by,
        });
    }
    let glossary: Vec<GlossaryChange> = raw
        .glossary
        .into_iter()
        .map(|g| GlossaryChange {
            term: g.term,
            say_as: g.say_as,
            note: g.note,
            by: g.by.unwrap_or(top_by),
        })
        .collect();
    for entry in &glossary {
        if entry.by == EditBy::Model
            && current
                .glossary
                .iter()
                .any(|old| old.term == entry.term && old.by == EditBy::You)
        {
            return Err("confirmed: A name you confirmed stays.".to_owned());
        }
    }
    let resolve_ref = |text: &str| -> std::result::Result<EntityId, String> {
        if let Some(key) = text.strip_prefix("new:") {
            return refs
                .get(key)
                .copied()
                .ok_or_else(|| format!("progress names an unknown ref {text:?}"));
        }
        let id = text
            .parse::<EntityId>()
            .map_err(|_| format!("a progress ref is \"E-n\" or \"new:<key>\", not {text:?}"))?;
        if current.entities.iter().any(|entity| entity.id == id) {
            Ok(id)
        } else {
            Err(format!("unknown entity id {id}"))
        }
    };
    let progress = raw
        .progress
        .map(|progress| -> std::result::Result<ProgressChange, String> {
            Ok(ProgressChange {
                summary: progress.summary,
                present: progress
                    .present
                    .iter()
                    .map(|text| resolve_ref(text))
                    .collect::<std::result::Result<_, _>>()?,
                place: progress.place.as_deref().map(resolve_ref).transpose()?,
            })
        })
        .transpose()?;
    let mut change = BibleChange {
        chapter,
        entities,
        glossary,
        progress,
        mentions: Vec::new(),
    };
    let mut pending = live_changes(ws, &book).map_err(|e| format!("{e:#}"))?;
    if let Some(found) = pending.iter_mut().find(|live| live.chapter == chapter) {
        *found = change.clone();
    } else {
        pending.push(change.clone());
    }
    let pending_bible = Bible::replay(&pending, current.version, &book);
    pending_bible.check_names()?;
    change.mentions = mentions(ws, chain, chapter, &pending_bible)?;
    Ok(change)
}
