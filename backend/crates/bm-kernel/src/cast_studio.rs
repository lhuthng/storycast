//! Characters & Cast Studio backend: incremental character-to-segment index,
//! cursor-paginated segment lookup, dry-run invalidation impact previews,
//! atomic voice replacement, and auditable character merges.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

use crate::bible::{Bible, Entity, EntityKind, Name, NameKind};
use crate::book::NodeId;
use crate::contracts::{Cast, CastEntry, Script, Take};
use crate::ids::{ChapterId, EntityId, Speaker, TakeId, Unit};
use crate::ledger::LogKind;
use crate::ops::{Op, OpClass, Target};
use crate::steps::StepId;
use crate::workspace::Workspace;

/// Summary of one character across the book's bible, cast, and scripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterSummary {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub voice: Option<String>,
    pub pinned: bool,
    pub segment_count: usize,
    pub chapter_count: usize,
}

/// One dialogue segment spoken by a character (metadata only; audio decoded lazily).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentItem {
    pub chapter_id: String,
    pub chapter_ordinal: usize,
    pub chapter_title: String,
    pub line_id: String,
    #[serde(default)]
    pub speaker: String,
    #[serde(default)]
    pub speaker_name: String,
    #[serde(default)]
    pub voice: Option<String>,
    pub text: String,
    pub mood: Vec<String>,
    pub audio_hash: Option<String>,
    pub duration: Option<f64>,
    #[serde(default)]
    pub stale: bool,
}

/// Cursor-paginated slice of a character's dialogue segments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentPage {
    pub character_id: String,
    pub total: usize,
    pub next_cursor: Option<usize>,
    pub items: Vec<SegmentItem>,
}

/// Exact dry-run invalidation impact before confirming a cast edit or merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactPreview {
    pub affected_segments: usize,
    pub affected_chapters: usize,
    pub affected_chapter_ids: Vec<String>,
    #[serde(default)]
    pub affected_takes: usize,
}

/// Incremental `character -> segments` index for fast UI browsing on large books.
#[derive(Debug, Default, Clone)]
pub struct CharacterIndex {
    characters: BTreeMap<String, CharacterSummary>,
    segments_by_char: BTreeMap<String, Vec<SegmentItem>>,
    /// Current cast voice per speaker key.
    cast_voices: BTreeMap<String, String>,
    /// Tracks which chapter each segment came from for incremental updates.
    chapter_ordinals: BTreeMap<ChapterId, (usize, String)>,
    /// Chapters that carry a script.
    scripted_chapters: BTreeSet<ChapterId>,
    announce_title: bool,
}

impl CharacterIndex {
    /// Builds the full index from a workspace's current book, bible, cast, and scripts.
    pub fn build(ws: &Workspace) -> Result<Self> {
        let mut idx = Self {
            announce_title: ws
                .settings()
                .get("book.announce_title")
                .and_then(|value| value.as_bool())
                .unwrap_or(true),
            ..Self::default()
        };
        let book = ws.tree()?;
        let bible: Bible = ws.get(&Unit::Book, None)?.unwrap_or_else(Bible::empty);
        let cast: Cast = ws
            .get(&Unit::Book, Some(StepId::RenderCast))?
            .or(ws.get(&Unit::Book, None)?)
            .unwrap_or_else(Cast::empty);

        let cast_map: BTreeMap<String, &CastEntry> = cast
            .entries
            .iter()
            .map(|e| (e.entity.to_string(), e))
            .collect();
        for entry in &cast.entries {
            idx.cast_voices
                .insert(entry.entity.to_string(), entry.voice.clone());
        }
        if let Some(slot) = cast
            .slots
            .iter()
            .find(|slot| slot.profile == "Narrator" && slot.n == 1)
        {
            idx.cast_voices
                .insert("narrator".to_owned(), slot.voice.clone());
        }

        for entity in &bible.entities {
            if entity.kind != EntityKind::Character {
                continue;
            }
            let id = entity.id.to_string();
            let (name, aliases) = entity_names(entity);
            let cast_entry = cast_map.get(&id).copied();
            idx.characters.insert(
                id.clone(),
                CharacterSummary {
                    id,
                    name,
                    aliases,
                    voice: cast_entry.map(|e| e.voice.clone()),
                    pinned: cast_entry.is_some_and(|e| e.pinned),
                    segment_count: 0,
                    chapter_count: 0,
                },
            );
        }

        if let Some(slot) = cast.slots.iter().find(|s| s.profile == "Narrator" && s.n == 1) {
            idx.characters.insert(
                "narrator".to_owned(),
                CharacterSummary {
                    id: "narrator".to_owned(),
                    name: "Narrator".to_owned(),
                    aliases: Vec::new(),
                    voice: Some(slot.voice.clone()),
                    pinned: true,
                    segment_count: 0,
                    chapter_count: 0,
                },
            );
        }

        // Include narrator and any cast entries not yet in bible.entities.
        for (id, entry) in &cast_map {
            idx.characters.entry(id.clone()).or_insert_with(|| CharacterSummary {
                id: id.clone(),
                name: id.clone(),
                aliases: Vec::new(),
                voice: Some(entry.voice.clone()),
                pinned: entry.pinned,
                segment_count: 0,
                chapter_count: 0,
            });
        }

        for (i, ch_id) in book.chapters().into_iter().enumerate() {
            let title = book
                .find(NodeId::Chapter { id: ch_id })
                .map(|n| n.title.clone())
                .unwrap_or_default();
            idx.chapter_ordinals.insert(ch_id, (i + 1, title));
            idx.index_chapter(ws, ch_id)?;
        }

        idx.recompute_counts();
        Ok(idx)
    }

    /// Incrementally refreshes a single chapter's segments without rescanning the book.
    pub fn update_chapter(&mut self, ws: &Workspace, chapter: ChapterId) -> Result<()> {
        let ch_str = chapter.to_string();
        for segs in self.segments_by_char.values_mut() {
            segs.retain(|s| s.chapter_id != ch_str);
        }
        self.index_chapter(ws, chapter)?;
        self.recompute_counts();
        Ok(())
    }

    fn index_chapter(&mut self, ws: &Workspace, chapter: ChapterId) -> Result<()> {
        let Some(script) = ws
            .get::<Script>(&Unit::Chapter { id: chapter }, Some(StepId::DigestAssemble))?
            .or(ws.get::<Script>(&Unit::Chapter { id: chapter }, None)?)
        else {
            return Ok(());
        };
        self.scripted_chapters.insert(chapter);
        let (ordinal, title) = self
            .chapter_ordinals
            .get(&chapter)
            .cloned()
            .unwrap_or((0, String::new()));
        let ch_str = chapter.to_string();

        for line in &script.lines {
            let char_id = speaker_key(&line.speaker);
            let take_unit = Unit::Take {
                id: TakeId::Line {
                    chapter,
                    line: line.id,
                },
            };
            let take = ws.get::<Take>(&take_unit, Some(StepId::RenderSpeak))?;
            self.characters.entry(char_id.clone()).or_insert_with(|| {
                CharacterSummary {
                    id: char_id.clone(),
                    name: char_id.clone(),
                    aliases: Vec::new(),
                    voice: None,
                    pinned: false,
                    segment_count: 0,
                    chapter_count: 0,
                }
            });
            let speaker_name = self
                .characters
                .get(&char_id)
                .map(|summary| summary.name.clone())
                .unwrap_or_else(|| char_id.clone());
            let voice = self.cast_voices.get(&char_id).cloned();
            let stale = take.is_some()
                && !crate::lines::saved_take_current(ws, &take_unit);
            self.segments_by_char
                .entry(char_id.clone())
                .or_default()
                .push(SegmentItem {
                    chapter_id: ch_str.clone(),
                    chapter_ordinal: ordinal,
                    chapter_title: title.clone(),
                    line_id: line.id.to_string(),
                    speaker: char_id,
                    speaker_name,
                    voice,
                    text: line.text.clone(),
                    mood: line.mood.clone(),
                    audio_hash: take.as_ref().map(|t| t.audio.hash.to_string()),
                    duration: take.as_ref().map(|t| t.duration),
                    stale,
                });
        }
        Ok(())
    }

    fn recompute_counts(&mut self) {
        for (id, summary) in &mut self.characters {
            if let Some(segs) = self.segments_by_char.get(id) {
                summary.segment_count = segs.len();
                let chapters: BTreeSet<&str> = segs.iter().map(|s| s.chapter_id.as_str()).collect();
                summary.chapter_count = chapters.len();
            } else {
                summary.segment_count = 0;
                summary.chapter_count = 0;
            }
        }
    }

    /// Lists all characters sorted by segment count descending, then name.
    pub fn characters(&self) -> Vec<CharacterSummary> {
        let mut list: Vec<CharacterSummary> = self.characters.values().cloned().collect();
        list.sort_by(|a, b| {
            b.segment_count
                .cmp(&a.segment_count)
                .then_with(|| a.name.cmp(&b.name))
        });
        list
    }

    /// Returns a cursor-paginated slice of dialogue segments for `character_id`.
    pub fn segments(&self, character_id: &str, cursor: usize, limit: usize) -> SegmentPage {
        let limit = limit.clamp(1, 200);
        let all = self
            .segments_by_char
            .get(character_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let total = all.len();
        let start = cursor.min(total);
        let end = (start + limit).min(total);
        let items = all[start..end].to_vec();
        let next_cursor = (end < total).then_some(end);
        SegmentPage {
            character_id: character_id.to_owned(),
            total,
            next_cursor,
            items,
        }
    }

    /// Computes exact invalidation impact for changing or merging `character_id`.
    pub fn impact_for(&self, character_id: &str) -> ImpactPreview {
        let segs = self
            .segments_by_char
            .get(character_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut chapter_ids: BTreeSet<String> =
            segs.iter().map(|s| s.chapter_id.clone()).collect();
        let mut affected_takes = segs.len();
        if character_id.eq_ignore_ascii_case("narrator") {
            for chapter in &self.scripted_chapters {
                chapter_ids.insert(chapter.to_string());
            }
            if self.announce_title {
                affected_takes += self.scripted_chapters.len();
            }
        }
        ImpactPreview {
            affected_segments: segs.len(),
            affected_chapters: chapter_ids.len(),
            affected_chapter_ids: chapter_ids.into_iter().collect(),
            affected_takes,
        }
    }
}

/// Replaces a character's voice in `Cast`, bumps cast version, and records an
/// auditable ledger event. Returns the exact invalidation impact.
pub fn apply_voice_replace(
    ws: &mut Workspace,
    character_id: &str,
    voice: &str,
    pinned: bool,
) -> Result<ImpactPreview> {
    if voice.trim().is_empty() {
        bail!("replacement voice cannot be empty");
    }
    let index = CharacterIndex::build(ws)?;
    let impact = index.impact_for(character_id);
    let mut cast: Cast = ws
        .get(&Unit::Book, Some(StepId::RenderCast))?
        .or(ws.get(&Unit::Book, None)?)
        .unwrap_or_else(Cast::empty);
    if character_id.eq_ignore_ascii_case("narrator") {
        if let Some(slot) = cast
            .slots
            .iter_mut()
            .find(|s| s.profile == "Narrator" && s.n == 1)
        {
            slot.voice = voice.to_owned();
        } else {
            cast.slots.push(crate::contracts::Slot {
                profile: "Narrator".to_owned(),
                n: 1,
                voice: voice.to_owned(),
            });
        }
    } else {
        let entity: EntityId = character_id
            .parse()
            .map_err(|e| anyhow::anyhow!("invalid character id {character_id:?}: {e}"))?;
        if let Some(entry) = cast.entries.iter_mut().find(|e| e.entity == entity) {
            entry.voice = voice.to_owned();
            entry.pinned = pinned;
        } else {
            cast.entries.push(CastEntry {
                entity,
                voice: voice.to_owned(),
                pinned,
            });
        }
    }
    cast.version = cast.version.saturating_add(1);
    ws.seed(StepId::RenderCast, &Unit::Book, &cast)?;
    let ws_name = ws.name().to_owned();
    ws.ledger_mut().append(LogKind::Op {
        class: OpClass::Edit,
        op: Op::Edit {
            workspace: ws_name,
            target: Target::Cast,
            action: "voice_replace".to_owned(),
            payload: json!({
                "character_id": character_id,
                "voice": voice,
                "pinned": pinned,
            }),
        },
        result: serde_json::to_value(&impact)?,
    })?;
    Ok(impact)
}

/// Dry-run impact preview for merging character `from_id` into `into_id`.
pub fn preview_character_merge(
    index: &CharacterIndex,
    from_id: &str,
    into_id: &str,
) -> Result<ImpactPreview> {
    validate_merge_ids(from_id, into_id)?;
    Ok(index.impact_for(from_id))
}

/// Atomically merges duplicate character `from_id` into canonical `into_id`:
/// - Absorbs `from`'s names as aliases on `into` in `Bible`
/// - Remaps `Speaker::Entity(from)` -> `Speaker::Entity(into)` in affected `Script`s
/// - Removes `from` from `Cast` (adopting `into`'s voice) and bumps `cast.version`
/// - Appends an auditable `character_merge` op event to `ledger.jsonl`.
pub fn apply_character_merge(
    ws: &mut Workspace,
    from_id: &str,
    into_id: &str,
) -> Result<ImpactPreview> {
    validate_merge_ids(from_id, into_id)?;
    let from_entity: EntityId = from_id
        .parse()
        .map_err(|e| anyhow::anyhow!("invalid source character id {from_id:?}: {e}"))?;
    let into_entity: EntityId = into_id
        .parse()
        .map_err(|e| anyhow::anyhow!("invalid target character id {into_id:?}: {e}"))?;

    let index = CharacterIndex::build(ws)?;
    let impact = index.impact_for(from_id);

    // 1. Update Bible: absorb names from `from` into `into`.
    let mut absorbed_aliases = Vec::new();
    let mut bible: Bible = ws.get(&Unit::Book, None)?.unwrap_or_else(Bible::empty);
    if let Some(from_pos) = bible.entities.iter().position(|e| e.id == from_entity) {
        let removed = bible.entities.remove(from_pos);
        if let Some(target) = bible.entities.iter_mut().find(|e| e.id == into_entity) {
            for name in removed.names {
                if !target.names.iter().any(|n| n.text == name.text) {
                    absorbed_aliases.push(name.text.clone());
                    target.names.push(Name {
                        kind: NameKind::Alias,
                        primary: false,
                        ..name
                    });
                }
            }
        } else {
            // Target wasn't in bible yet; promote `removed` under `into_entity`.
            let mut promoted = removed;
            promoted.id = into_entity;
            bible.entities.push(promoted);
        }
        ws.put(&Unit::Book, &bible)?;
    }

    // 2. Remap affected chapter Scripts so render.lines / render.speak rekey only affected takes.
    for ch_str in &impact.affected_chapter_ids {
        let ch_id: ChapterId = ch_str
            .parse()
            .map_err(|e| anyhow::anyhow!("parsing chapter id {ch_str}: {e}"))?;
        let unit = Unit::Chapter { id: ch_id };
        if let Some(mut script) = ws
            .get::<Script>(&unit, Some(StepId::DigestAssemble))?
            .or(ws.get::<Script>(&unit, None)?)
        {
            let mut changed = false;
            for line in &mut script.lines {
                if let Speaker::Entity { id: ref mut ent } = line.speaker {
                    if *ent == from_entity {
                        *ent = into_entity;
                        changed = true;
                    }
                }
            }
            if changed {
                ws.seed(StepId::DigestAssemble, &unit, &script)?;
            }
        }
    }

    // 3. Remove `from` from Cast so `into`'s voice governs all remapped lines.
    let mut cast: Cast = ws
        .get(&Unit::Book, Some(StepId::RenderCast))?
        .or(ws.get(&Unit::Book, None)?)
        .unwrap_or_else(Cast::empty);
    let before = cast.entries.len();
    cast.entries.retain(|e| e.entity != from_entity);
    if cast.entries.len() != before {
        cast.version = cast.version.saturating_add(1);
        ws.seed(StepId::RenderCast, &Unit::Book, &cast)?;
    }

    // 4. Record auditable ledger op.
    let ws_name = ws.name().to_owned();
    ws.ledger_mut().append(LogKind::Op {
        class: OpClass::Edit,
        op: Op::Edit {
            workspace: ws_name,
            target: Target::Bible,
            action: "character_merge".to_owned(),
            payload: json!({
                "from": from_id,
                "into": into_id,
                "aliases_absorbed": absorbed_aliases,
            }),
        },
        result: serde_json::to_value(&impact)?,
    })?;

    Ok(impact)
}

fn validate_merge_ids(from_id: &str, into_id: &str) -> Result<()> {
    if from_id.trim().is_empty() || into_id.trim().is_empty() {
        bail!("character ids for merge cannot be empty");
    }
    if from_id == into_id {
        bail!("cannot merge character {from_id:?} into itself");
    }
    Ok(())
}

fn entity_names(entity: &Entity) -> (String, Vec<String>) {
    let primary = entity
        .names
        .iter()
        .find(|n| n.primary)
        .or_else(|| entity.names.first())
        .map(|n| n.text.clone())
        .unwrap_or_else(|| entity.id.to_string());
    let aliases = entity
        .names
        .iter()
        .filter(|n| n.text != primary)
        .map(|n| n.text.clone())
        .collect();
    (primary, aliases)
}

fn speaker_key(speaker: &Speaker) -> String {
    match speaker {
        Speaker::Narrator => "narrator".to_owned(),
        Speaker::Entity { id } => id.to_string(),
        Speaker::Anonymous { n, .. } | Speaker::Unnumbered { n } => format!("anon:{n}"),
    }
}

#[cfg(test)]
mod tests;
