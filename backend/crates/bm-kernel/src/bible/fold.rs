//! Folding change sets, snapshots and the Names invariant.

use super::*;
use std::collections::HashMap;

use crate::book::Book;

impl Bible {
    /// The empty bible: no entities and version zero.
    pub fn empty() -> Bible {
        Bible {
            version: 0,
            entities: Vec::new(),
            glossary: Vec::new(),
            progress: Vec::new(),
            relations: Vec::new(),
        }
    }

    /// Folds change sets in reading order into one bible.
    pub fn replay(changes: &[BibleChange], version: u64, book: &Book) -> Bible {
        let order = reading_order(book);
        let mut sorted: Vec<&BibleChange> = changes.iter().collect();
        sorted.sort_by_key(|change| order.get(&change.chapter).copied().unwrap_or(usize::MAX));
        let mut bible = Bible {
            version,
            ..Bible::empty()
        };
        let mut by_id: HashMap<EntityId, usize> = HashMap::new();
        for change in sorted {
            apply(&mut bible, &mut by_id, change, &order);
        }
        bible.entities.sort_by_key(|entity| entity.id);
        bible
    }

    /// The bible as of one chapter, or the whole bible when `at` is `None`.
    pub fn as_of(&self, book: &Book, at: Option<ChapterId>) -> Bible {
        let Some(at) = at else {
            return self.clone();
        };
        let chapters = book.chapters();
        let pos = |id: ChapterId| chapters.iter().position(|found| *found == id);
        let Some(at_pos) = pos(at) else {
            return self.clone();
        };
        let before = |id: ChapterId| pos(id).map_or(id == at, |p| p <= at_pos);
        let order = reading_order(book);
        let mut bible = Bible {
            version: self.version,
            entities: Vec::new(),
            glossary: self
                .glossary
                .iter()
                .filter(|entry| before(entry.since))
                .cloned()
                .collect(),
            progress: self
                .progress
                .iter()
                .filter(|entry| before(entry.chapter))
                .cloned()
                .collect(),
            relations: self
                .relations
                .iter()
                .filter(|relation| {
                    before(relation.since) && relation.until.is_none_or(|until| !before(until))
                })
                .cloned()
                .collect(),
        };
        for entity in &self.entities {
            if !entity.names.iter().any(|name| before(name.since)) {
                continue;
            }
            let mut entity = entity.clone();
            entity.state.retain(|state| before(state.since));
            entity.hints.retain(|hint| before(hint.since));
            set_primary(&mut entity, at, &order);
            bible.entities.push(entity);
        }
        bible
    }

    /// The part of the bible a chapter's prompt shows: the snapshot as of
    /// `at` with only the last `window` progress entries.
    pub fn slice_at(&self, book: &Book, at: Option<ChapterId>, window: usize) -> Bible {
        let mut slice = match at {
            Some(at) => self.as_of(book, Some(at)),
            None => Bible::empty(),
        };
        if slice.progress.len() > window {
            slice.progress = slice.progress.split_off(slice.progress.len() - window);
        }
        slice
    }

    /// Checks the Names invariant.
    pub fn check_names(&self) -> std::result::Result<(), String> {
        for entity in &self.entities {
            let primaries: Vec<&Name> = entity.names.iter().filter(|name| name.primary).collect();
            if primaries.len() != 1 {
                return Err(format!(
                    "entity {} has {} primary names, not 1",
                    entity.id,
                    primaries.len()
                ));
            }
            let active_real = entity
                .names
                .iter()
                .any(|name| name.until.is_none() && name.kind == NameKind::Real);
            if active_real && primaries[0].kind != NameKind::Real {
                return Err(format!(
                    "entity {} has an active real name, so its primary name is real ({:?})",
                    entity.id, primaries[0].kind
                ));
            }
        }
        type Held = Vec<(EntityId, ChapterId, Option<ChapterId>)>;
        let mut held: HashMap<String, Held> = HashMap::new();
        for entity in &self.entities {
            for name in &entity.names {
                if name.kind == NameKind::Description {
                    continue;
                }
                held.entry(name.text.clone())
                    .or_default()
                    .push((entity.id, name.since, name.until));
            }
        }
        for (text, spans) in held {
            for i in 0..spans.len() {
                for j in i + 1..spans.len() {
                    if spans[i].0 == spans[j].0 {
                        continue;
                    }
                    if !comes_before(&spans, i, spans[j].1) && !comes_before(&spans, j, spans[i].1)
                    {
                        return Err(format!(
                            "the name {text:?} belongs to both {} and {} at the same time",
                            spans[i].0, spans[j].0
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Whether the span at `start` ends at or before a hand-off to the chapter
/// `target`, following the hand-offs the log recorded.
fn comes_before(
    spans: &[(EntityId, ChapterId, Option<ChapterId>)],
    start: usize,
    target: ChapterId,
) -> bool {
    let mut at = spans[start].2;
    for _ in 0..=spans.len() {
        let Some(until) = at else {
            return false;
        };
        if until == target {
            return true;
        }
        let Some(next) = spans
            .iter()
            .position(|other| other.0 != spans[start].0 && other.1 == until)
        else {
            return false;
        };
        at = spans[next].2;
    }
    false
}

pub(super) fn reading_order(book: &Book) -> HashMap<ChapterId, usize> {
    book.chapters()
        .into_iter()
        .enumerate()
        .map(|(at, id)| (id, at))
        .collect()
}

fn not_after(order: &HashMap<ChapterId, usize>, chapter: ChapterId, other: ChapterId) -> bool {
    match (order.get(&other), order.get(&chapter)) {
        (Some(other), Some(chapter)) => other <= chapter,
        _ => other == chapter,
    }
}

pub(crate) fn active_name(book: &Book, chapter: ChapterId, name: &Name) -> bool {
    let order = reading_order(book);
    active_at(&order, chapter, name)
}

pub(super) fn active_at(
    order: &HashMap<ChapterId, usize>,
    chapter: ChapterId,
    name: &Name,
) -> bool {
    not_after(order, chapter, name.since)
        && name
            .until
            .is_none_or(|until| !not_after(order, chapter, until))
}

fn apply(
    bible: &mut Bible,
    by_id: &mut HashMap<EntityId, usize>,
    change: &BibleChange,
    order: &HashMap<ChapterId, usize>,
) {
    let chapter = change.chapter;
    for ec in &change.entities {
        let index = match by_id.get(&ec.id).copied() {
            Some(index) => index,
            None => {
                let index = bible.entities.len();
                bible.entities.push(Entity {
                    id: ec.id,
                    kind: ec.kind,
                    names: Vec::new(),
                    state: Vec::new(),
                    hints: Vec::new(),
                });
                by_id.insert(ec.id, index);
                index
            }
        };
        for nc in &ec.names {
            if nc.kind != NameKind::Description {
                for (other_index, other) in bible.entities.iter_mut().enumerate() {
                    if other_index == index {
                        continue;
                    }
                    for name in &mut other.names {
                        if name.kind == NameKind::Description || name.text != nc.text {
                            continue;
                        }
                        if active_at(order, chapter, name) {
                            name.until = Some(chapter);
                        }
                    }
                }
            }
            let entity = &mut bible.entities[index];
            let duplicate = entity
                .names
                .iter()
                .any(|name| name.text == nc.text && name.kind == nc.kind);
            if !duplicate {
                entity.names.push(Name {
                    text: nc.text.clone(),
                    kind: nc.kind,
                    primary: false,
                    since: chapter,
                    until: None,
                    by: ec.by,
                });
            }
        }
        for sc in &ec.state {
            let entity = &mut bible.entities[index];
            entity.state.push(State {
                field: sc.field.clone(),
                value: sc.value.clone(),
                since: chapter,
                by: ec.by,
            });
        }
        for hc in &ec.hints {
            let entity = &mut bible.entities[index];
            if let Some(existing) = entity.hints.iter().position(|hint| hint.field == hc.field) {
                let hint = &entity.hints[existing];
                if ec.by == EditBy::Model && (hint.since != chapter || hint.confirmed || hint.by == EditBy::You) {
                    continue;
                }
                entity.hints.remove(existing);
            }
            entity.hints.push(Hint {
                field: hc.field.clone(),
                values: hc.values.clone(),
                avoid: hc.avoid.clone(),
                confirmed: ec.by == EditBy::You,
                since: chapter,
                by: ec.by,
            });
        }
        let entity = &mut bible.entities[index];
        set_primary(entity, chapter, order);
        for (other_index, other) in bible.entities.iter_mut().enumerate() {
            if other_index != index {
                set_primary(other, chapter, order);
            }
        }
    }
    for gc in &change.glossary {
        if let Some(existing) = bible.glossary.iter().find(|entry| entry.term == gc.term) {
            if existing.since != chapter && gc.by == EditBy::Model {
                continue;
            }
            if existing.say_as == gc.say_as && existing.note == gc.note {
                continue;
            }
        }
        bible.glossary.retain(|entry| entry.term != gc.term);
        bible.glossary.push(Glossary {
            term: gc.term.clone(),
            say_as: gc.say_as.clone(),
            note: gc.note.clone(),
            since: chapter,
            by: gc.by,
        });
    }
    if let Some(pc) = &change.progress {
        bible.progress.retain(|entry| entry.chapter != chapter);
        bible.progress.push(Progress {
            chapter,
            summary: pc.summary.clone(),
            present: pc.present.clone(),
            place: pc.place,
        });
    }
}

fn set_primary(entity: &mut Entity, at: ChapterId, order: &HashMap<ChapterId, usize>) {
    let active = |name: &Name| active_at(order, at, name);
    let when = |name: &Name| order.get(&name.since).copied().unwrap_or(usize::MAX);
    let old_primary = entity.names.iter().position(|name| name.primary);
    let active_names: Vec<usize> = entity
        .names
        .iter()
        .enumerate()
        .filter(|(_, name)| active(name))
        .map(|(index, _)| index)
        .collect();
    let chosen = active_names
        .iter()
        .copied()
        .filter(|index| entity.names[*index].kind == NameKind::Real)
        .max_by_key(|index| (when(&entity.names[*index]), *index))
        .or_else(|| old_primary.filter(|index| active_names.contains(index)))
        .or_else(|| {
            active_names
                .iter()
                .copied()
                .find(|index| entity.names[*index].kind != NameKind::Description)
        })
        .or_else(|| active_names.first().copied())
        .or_else(|| {
            entity
                .names
                .iter()
                .enumerate()
                .filter(|(_, name)| not_after(order, at, name.since))
                .max_by_key(|(index, name)| (when(name), *index))
                .map(|(index, _)| index)
        })
        .or(old_primary)
        .or_else(|| (!entity.names.is_empty()).then_some(0));
    if let Some(chosen) = chosen {
        let was_real = old_primary.is_some_and(|index| entity.names[index].kind == NameKind::Real);
        if entity.names[chosen].kind == NameKind::Real && !was_real {
            if let Some(old) = old_primary {
                if old != chosen && entity.names[old].kind != NameKind::Real {
                    entity.names[old].kind = NameKind::Title;
                }
            }
        }
        for (index, name) in entity.names.iter_mut().enumerate() {
            name.primary = index == chosen;
        }
    }
}
