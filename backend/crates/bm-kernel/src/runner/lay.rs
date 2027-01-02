//! What a step reads on a unit, and the key it writes under: one laying for
//! the runner, the plan and the packet (spec §4, §9).

use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::bible::{self, Bible};
use crate::book::{Book, Node, NodeId};
use crate::chain::Chain;
use crate::contracts::version;
use crate::decl::{decl, Live};
use crate::ids::{ChapterId, Unit};
use crate::keys::{artifact_key, sha256, Hash32, Key, KeyBuilder};
use crate::parts;
use crate::script::Script;
use crate::steps::{kind, Kind, StepId};
use crate::workspace::Workspace;

/// The step's action: the program a function ships, or one call to the
/// provider, part by part.
pub(crate) enum Act {
    Program(Rc<Script>),
    Model,
    Driver,
}

/// A step laid on a unit: what it runs, what it reads and what it writes.
pub(crate) struct Laid {
    pub writes: &'static str,
    pub act: Act,
    /// The one contract it reads, when it reads only that.
    pub contract: Option<&'static str>,
    /// The keys of what it reads, in the order of the step's row.
    pub inputs: Vec<Key>,
    /// The old key-chained inputs, so old records with the same content stay current.
    pub legacy: Vec<Key>,
    /// `ctx.input`: the artifact itself when it reads one thing, else a field per read.
    pub input: Value,
    /// `ctx.artifacts`: the contracts it reads, by name.
    pub artifacts: Value,
    /// How many parts the step writes, when it writes one artifact per part.
    pub part_count: Option<usize>,
    /// Pending jump feedback the next call must see.
    pub feedback: Vec<String>,
    /// The input slot carrying the model plan key, when one was pushed.
    pub model_slot: Option<usize>,
    pub key: Key,
    pub implementation: Hash32,
}

/// Whether an accepted record is still current for this laying: under its key,
/// or from an older key scheme with the same input content.
pub(crate) fn record_current(
    ws: &Workspace,
    step: StepId,
    record: &crate::ledger::ArtifactRecord,
    laid: &Laid,
) -> bool {
    if record.key == laid.key {
        return true;
    }
    if record.implementation.is_none() || laid.inputs.is_empty() {
        return false;
    }
    // Engine steps hashed the full engine registry before; ignore that slot.
    let engine_step = matches!(
        step,
        StepId::RenderCast | StepId::RenderLines | StepId::RenderSpeak
    );
    let limit = if engine_step {
        laid.inputs.len().saturating_sub(1)
    } else {
        laid.inputs.len()
    };
    // Records from before model plan keys lack that one input slot; compare the rest.
    let skip_model = if laid.inputs.len() == record.inputs.len() + 1 {
        laid.model_slot.filter(|&slot| slot < limit)
    } else {
        None
    };
    let expected_len = limit - usize::from(skip_model.is_some());
    if expected_len == 0 || record.inputs.len() < expected_len {
        return false;
    }
    let mut ri = 0usize;
    for (i, expected) in laid.inputs.iter().take(limit).enumerate() {
        if Some(i) == skip_model {
            continue;
        }
        let old = record.inputs[ri];
        ri += 1;
        if old == *expected || old == laid.legacy[i] {
            continue;
        }
        let hash: Hash32 = (*expected).into();
        if ws.ledger().keys_for_hash(hash).contains(&old) {
            continue;
        }
        return false;
    }
    true
}

/// How a step stands on a unit.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Laying {
    Ready(Laid),
    /// What it reads is not in the store.
    Waiting,
    /// This build cannot run it.
    Unavailable,
    /// The step does not apply on this unit, for the reason given.
    Skipped(&'static str),
}

/// Lays `step` on `unit`: whether it can run here, whether what it reads is
/// there, and the key it writes under.
pub(crate) fn lay(ws: &Workspace, chain: &Chain, unit: &Unit, step: StepId) -> Result<Laying> {
    let row = decl(step);
    let Some(writes) = row.writes else {
        return Ok(Laying::Unavailable);
    };
    // Sound off skips both sound steps before what runs them is looked up.
    if matches!(step, StepId::DigestSound | StepId::RenderSound) && !sound_on(ws) {
        return Ok(Laying::Skipped("sound is off"));
    }
    if matches!(
        step,
        StepId::RenderCast | StepId::RenderLines | StepId::RenderSpeak
    ) && chain.engine().is_none()
    {
        return Ok(Laying::Unavailable);
    }
    let act = if kind(step) == Kind::Model {
        match chain.provider() {
            Some(_) => Act::Model,
            None => return Ok(Laying::Unavailable),
        }
    } else if kind(step) == Kind::Driver {
        Act::Driver
    } else {
        match chain.program(step) {
            Some(function) => Act::Program(function.clone()),
            None => return Ok(Laying::Unavailable),
        }
    };
    if row.take_job {
        let Unit::Take { id } = *unit else {
            bail!("{step} runs on a take")
        };
        if matches!(id, crate::ids::TakeId::Sound { .. }) {
            bail!("{step} runs on a speech take")
        }
    }
    if row.part_job {
        let Unit::Part { id: part } = *unit else {
            bail!("{step} runs on a part")
        };
        if step == StepId::DigestAttribution
            && ws
                .ledger()
                .current("BibleChange", &Unit::Chapter { id: part.chapter })
                .is_none()
        {
            return Ok(Laying::Waiting);
        }
    }
    // The judge's rule needs no input, so it comes before its reads.
    if step == StepId::DigestJudge {
        let on = ws
            .settings()
            .get("features.judge")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !on {
            return Ok(Laying::Skipped("the judge is off"));
        }
    }
    let mut fields = Map::new();
    let mut artifacts = Map::new();
    let mut keys = Vec::new();
    let mut legacy = Vec::new();
    let mut chosen: Option<&'static str> = None;
    if row.all_parts {
        let Unit::Chapter { id: chapter } = *unit else {
            bail!("{step} runs on a chapter")
        };
        if row.reads.is_empty() {
            bail!("{step} reads no part contract")
        }
        let current = parts::current_parts(ws, chain, chapter);
        let Some(ids) = current.all() else {
            return Ok(Laying::Waiting);
        };
        for read in row.reads {
            if *read == "SoundCues" {
                // A chapter contract read beside the parts, not one per part.
                if step == StepId::DigestAssemble && !sound_on(ws) {
                    continue;
                }
                let Some(record) = ws.ledger().current(read, &Unit::Chapter { id: chapter }) else {
                    return Ok(Laying::Waiting);
                };
                let value: Value = ws.store().get_json(&record.hash)?;
                keys.push(Key::from(record.hash));
                legacy.push(record.key);
                artifacts.insert((*read).to_owned(), value.clone());
                fields.insert((*read).to_owned(), value);
                continue;
            }
            let mut values = Vec::new();
            for id in ids {
                let part = Unit::Part { id: *id };
                let Some(record) = ws.ledger().current(read, &part) else {
                    return Ok(Laying::Waiting);
                };
                let value: Value = ws.store().get_json(&record.hash)?;
                keys.push(Key::from(record.hash));
                legacy.push(record.key);
                values.push(value);
            }
            let values = Value::Array(values);
            artifacts.insert((*read).to_owned(), values.clone());
            fields.insert((*read).to_owned(), values);
        }
    } else if step != StepId::MergeMix {
        if !row.one_of.is_empty() {
            let found = row.one_of.iter().find_map(|name| {
                ws.ledger()
                    .current(name, unit)
                    .map(|record| (*name, record))
            });
            let Some((name, record)) = found else {
                return Ok(Laying::Waiting);
            };
            let value: Value = ws.store().get_json(&record.hash)?;
            keys.push(Key::from(record.hash));
            legacy.push(record.key);
            artifacts.insert(name.to_owned(), value.clone());
            fields.insert(name.to_owned(), value);
            chosen = Some(name);
        }
        for read in row.reads {
            let at = if matches!(*read, "Book" | "Bible" | "Cast") {
                Unit::Book
            } else {
                *unit
            };
            let Some(record) = ws.ledger().current(read, &at) else {
                return Ok(Laying::Waiting);
            };
            let value: Value = ws.store().get_json(&record.hash)?;
            keys.push(Key::from(record.hash));
            legacy.push(record.key);
            artifacts.insert((*read).to_owned(), value.clone());
            fields.insert((*read).to_owned(), value);
        }
    }
    if row.part_job && step == StepId::DigestAttribution {
        let Unit::Part { id: part } = *unit else {
            bail!("{step} runs on a part")
        };
        let book: Book = ws.tree()?;
        let snapshot = bible::current(ws)?.as_of(&book, Some(part.chapter));
        let mentioned =
            bible::mentions(ws, chain, part.chapter, &snapshot).map_err(anyhow::Error::msg)?;
        let ids = mentioned
            .iter()
            .find(|entry| entry.part == part)
            .map_or_else(Vec::new, |entry| entry.entities.clone());
        let entities: Vec<crate::bible::Entity> = snapshot
            .entities
            .into_iter()
            .filter(|entity| {
                ids.contains(&entity.id)
                    || entity.hints.iter().any(|hint| {
                        hint.field == "voice" && hint.values.iter().any(|value| value == "system")
                    })
            })
            .collect();
        let slice = json!({ "entities": entities });
        fields.insert("Bible".to_owned(), slice.clone());
        artifacts.insert("Bible".to_owned(), slice.clone());
        let slice_key = Key::from(sha256(&serde_json::to_vec(&slice)?));
        keys.push(slice_key);
        legacy.push(slice_key);
    }
    if step == StepId::DigestBible {
        let Unit::Chapter { id: chapter } = *unit else {
            bail!("{step} runs on a chapter")
        };
        let book: Book = ws.tree()?;
        let bible = bible::current(ws)?;
        let chapters = book.chapters();
        let Some(position) = chapters.iter().position(|found| *found == chapter) else {
            bail!("chapter {chapter} is not in the book")
        };
        let previous = position.checked_sub(1).map(|at| chapters[at]);
        let window = ws
            .settings()
            .get("digest.progress_chapters")
            .and_then(Value::as_u64)
            .map(|n| n.min(usize::MAX as u64) as usize)
            .unwrap_or(10);
        let slice = match previous {
            Some(previous) => bible.slice_at(&book, Some(previous), window),
            None => Bible::empty(),
        };
        let start = position.saturating_sub(window);
        let mut missing = Vec::new();
        for id in &chapters[start..position] {
            if ws
                .ledger()
                .current("BibleChange", &Unit::Chapter { id: *id })
                .is_none()
            {
                missing.push(id.to_string());
            }
        }
        if !missing.is_empty() {
            return Ok(Laying::Waiting);
        }
        let previous_excerpt = match previous {
            Some(prev) => tail_excerpt(ws, prev, 600)?,
            None => String::new(),
        };
        let slice_value = serde_json::to_value(&slice)?;
        let missing_value = json!(missing);
        let excerpt_value = json!(previous_excerpt);
        fields.insert("Bible".to_owned(), slice_value.clone());
        artifacts.insert("Bible".to_owned(), slice_value.clone());
        fields.insert("missing".to_owned(), missing_value.clone());
        artifacts.insert("missing".to_owned(), missing_value.clone());
        fields.insert("previous_excerpt".to_owned(), excerpt_value.clone());
        artifacts.insert("previous_excerpt".to_owned(), excerpt_value);
        let mut keyed = slice.clone();
        keyed.version = 0;
        let canonical = json!({
            "Bible": keyed,
            "missing": missing,
            "previous_excerpt": previous_excerpt,
            "progress_chapters": window,
        });
        let canonical_key = Key::from(sha256(&serde_json::to_vec(&canonical)?));
        keys.push(canonical_key);
        legacy.push(canonical_key);
    }
    if step == StepId::RenderSound {
        let sound = ws
            .settings()
            .get("sound")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let sound_key = Key::from(sha256(&serde_json::to_vec(&sound)?));
        keys.push(sound_key);
        legacy.push(sound_key);
    }
    if step == StepId::RenderCast {
        let Unit::Book = *unit else {
            bail!("{step} runs on the book")
        };
        let book: Book = ws.tree()?;
        let chapters = cast_chapters(ws, &book)?;
        let mut scripts = Vec::new();
        for id in &chapters {
            let Some(record) = ws.ledger().current("Script", &Unit::Chapter { id: *id }) else {
                continue;
            };
            let script: Value = ws.store().get_json(&record.hash)?;
            keys.push(Key::from(record.hash));
            legacy.push(record.key);
            scripts.push(json!({ "chapter": id, "script": script }));
        }
        if scripts.is_empty() {
            return Ok(Laying::Waiting);
        }
        fields.insert("Scripts".to_owned(), json!(scripts));
        artifacts.insert("Scripts".to_owned(), json!(scripts));
        for (name, path) in [("casting", "casting"), ("language", "language")] {
            let value = ws
                .settings()
                .get(path)
                .cloned()
                .unwrap_or_else(|| json!({}));
            let value_key = Key::from(sha256(&serde_json::to_vec(&value)?));
            keys.push(value_key);
            legacy.push(value_key);
            fields.insert(name.to_owned(), value.clone());
            artifacts.insert(name.to_owned(), value);
        }
        let engine_key = chain.engine_key().expect("an engine is bound");
        keys.push(engine_key);
        legacy.push(engine_key);
    }
    if step == StepId::RenderLines {
        let Unit::Chapter { id } = *unit else {
            bail!("{step} runs on a chapter")
        };
        let Some(node) = chapter(ws, id)? else {
            return Ok(Laying::Waiting);
        };
        let title = node
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        fields.insert("title".to_owned(), json!(title));
        artifacts.insert("title".to_owned(), json!(title));
        let title_key = Key::from(sha256(title.as_bytes()));
        keys.push(title_key);
        legacy.push(title_key);
        let engine_key = chain.engine_key().expect("an engine is bound");
        keys.push(engine_key);
        legacy.push(engine_key);
    }
    if step == StepId::RenderSpeak {
        // Place precision before engine_key so record_current marks old-precision
        // takes stale without invalidating TakeSpec/render.lines or default workspaces.
        if let Some(precision) = ws
            .settings()
            .get("speak")
            .and_then(|v| v.get("precision"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "default")
        {
            let prec_key = KeyBuilder::new()
                .text("speak.precision")
                .text(precision)
                .finish();
            keys.push(prec_key);
            legacy.push(prec_key);
            fields.insert("speak_precision".to_owned(), json!(precision));
        }
        let engine_key = chain.engine_key().expect("an engine is bound");
        keys.push(engine_key);
        legacy.push(engine_key);
    }
    if row.live != Live::Nothing {
        // The settings are what the step runs on, so they are an input.
        let crawl = ws
            .settings()
            .get("crawl")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let crawl_key = Key::from(sha256(&serde_json::to_vec(&crawl)?));
        keys.push(crawl_key);
        legacy.push(crawl_key);
        fields.insert("crawl".to_owned(), crawl);
        if row.live == Live::CrawlAndChapter {
            let Unit::Chapter { id } = *unit else {
                bail!("{step} runs on a chapter")
            };
            let Some(node) = chapter(ws, id)? else {
                return Ok(Laying::Waiting);
            };
            let chapter_key = KeyBuilder::new()
                .text("chapter")
                .text(&id.to_string())
                .finish();
            keys.push(chapter_key);
            legacy.push(chapter_key);
            fields.insert("chapter".to_owned(), node);
        }
    }
    if step == StepId::MergeMix {
        let Unit::Chapter { id: chapter } = *unit else {
            bail!("{step} runs on a chapter")
        };
        let Some(collected) = crate::mix::collect(ws, chapter).map_err(anyhow::Error::msg)? else {
            return Ok(Laying::Waiting);
        };
        for record in &collected.records {
            keys.push(Key::from(record.hash));
            legacy.push(record.key);
        }
        let raw_mix = ws
            .settings()
            .get("mix")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mix_key = Key::from(sha256(&serde_json::to_vec(&raw_mix)?));
        keys.push(mix_key);
        legacy.push(mix_key);
        let rel = crate::mix::output_rel_path(ws, chapter).map_err(anyhow::Error::msg)?;
        let rel_key = Key::from(sha256(rel.as_bytes()));
        keys.push(rel_key);
        legacy.push(rel_key);
        let takes = Value::Array(collected.takes.clone());
        let sound_takes = Value::Array(collected.sound_takes.clone());
        fields.insert("Script".to_owned(), collected.script.clone());
        fields.insert("Takes".to_owned(), takes.clone());
        fields.insert("SoundTakes".to_owned(), sound_takes.clone());
        fields.insert("output".to_owned(), json!(rel));
        artifacts.insert("Script".to_owned(), collected.script);
        artifacts.insert("Takes".to_owned(), takes);
        artifacts.insert("SoundTakes".to_owned(), sound_takes);
    }
    if step == StepId::DigestTranslate {
        let target = ws
            .settings()
            .get("language.target")
            .and_then(Value::as_str)
            .unwrap_or("");
        let language = fields
            .get("SourceText")
            .and_then(|value| value.get("language"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if target.is_empty() || crate::engine::base_tag(target) == crate::engine::base_tag(language)
        {
            return Ok(Laying::Skipped(
                "the source and the target language are the same",
            ));
        }
    }
    let contract = if row.all_parts
        || row.part_job
        || matches!(step, StepId::RenderCast | StepId::RenderLines)
    {
        None
    } else {
        chosen.or_else(|| {
            if row.reads.len() == 1 && row.live == Live::Nothing {
                Some(row.reads[0])
            } else {
                None
            }
        })
    };
    let input = match (contract, fields.len()) {
        (Some(_), 1) => fields.into_values().next().expect("one field"),
        _ => Value::Object(fields),
    };
    let text = if row.parts {
        match parts::text_of(&input) {
            Some(text) => Some(text),
            None => bail!("{step} has no text to cut in its input"),
        }
    } else {
        None
    };
    let part_count = if row.writes_parts {
        let context_provider = if kind(step) == Kind::Model {
            crate::models::provider_with_min_context(ws.settings(), chain.providers(), step)
        } else {
            chain.provider().cloned()
        };
        let provider = context_provider.as_ref().or_else(|| chain.provider());
        let spec = provider.map(|p| p.spec(step)).unwrap_or_default();
        let fixed = if kind(step) == Kind::Model {
            super::model::fixed_chars(chain, step, provider)
        } else {
            0
        };
        let chars = parts::part_chars(ws.settings(), provider, &spec, fixed);
        Some(parts::cut(text.as_deref().unwrap_or(""), chars).len())
    } else {
        None
    };
    let mut model_slot = None;
    if crate::models::is_model_step(step) {
        if let Some(model_key) = crate::models::model_plan_key(
            ws.settings(),
            Some(chain.providers()),
            step,
        ) {
            let key = Key::from(model_key);
            model_slot = Some(keys.len());
            keys.push(key);
            legacy.push(key);
        }
    }
    let implementation = chain.implementation(step, row.version);
    if let Some(feedback) = ws.ledger().jump_feedback(unit, step) {
        let feedback_key = Key::from(sha256(feedback.as_bytes()));
        keys.push(feedback_key);
        legacy.push(feedback_key);
    }
    let feedback = ws
        .ledger()
        .pending_feedback(unit, step)
        .map_or_else(Vec::new, |line| vec![line]);
    let key = artifact_key(
        writes,
        version(writes).map_err(anyhow::Error::msg)?[0],
        &keys,
        implementation,
        None,
    );
    Ok(Laying::Ready(Laid {
        writes,
        act,
        contract,
        inputs: keys,
        legacy,
        input,
        artifacts: Value::Object(artifacts),
        part_count,
        feedback,
        model_slot,
        key,
        implementation,
    }))
}

/// The chapters `render.cast` reads, in reading order: all of them, or the
/// range `settings.range` names.
fn cast_chapters(ws: &Workspace, book: &Book) -> Result<Vec<ChapterId>> {
    super::schedule::settings_chapters(ws, book)
}

/// The chapter's node in the Book, as `ctx.input.chapter`.
fn chapter(ws: &Workspace, id: ChapterId) -> Result<Option<Value>> {
    let book: Book = ws.tree()?;
    let mut found: Option<Value> = None;
    fn walk(nodes: &[Node], id: ChapterId, found: &mut Option<Value>) {
        for node in nodes {
            if node.id == (NodeId::Chapter { id }) {
                *found = Some(json!({
                    "id": id.to_string(),
                    "kind": node.kind,
                    "ordinal": node.ordinal,
                    "title": node.title,
                    "url": node.url,
                    "chapter": node.chapter,
                }));
                return;
            }
            walk(&node.children, id, found);
            if found.is_some() {
                return;
            }
        }
    }
    walk(&book.tree, id, &mut found);
    Ok(found)
}

#[cfg(test)]
mod tests;

/// Whether the sound steps run (`features.sound`, on unless turned off).
fn sound_on(ws: &Workspace) -> bool {
    ws.settings()
        .get("features.sound")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The last `max_chars` characters of a chapter's `ChapterText` paragraphs.
fn tail_excerpt(ws: &Workspace, chapter: ChapterId, max_chars: usize) -> Result<String> {
    let Some(record) = ws
        .ledger()
        .current("ChapterText", &Unit::Chapter { id: chapter })
    else {
        return Ok(String::new());
    };
    let text: crate::contracts::ChapterText = ws.store().get_json(&record.hash)?;
    let joined = text.paragraphs.join("\n");
    let count = joined.chars().count();
    if count <= max_chars {
        return Ok(joined);
    }
    Ok(joined.chars().skip(count - max_chars).collect())
}
