//! Sound pools: the entries a pack's assets hold, their vocabulary, the tag
//! matcher and the prepared sound take (spec §4, §6, §22).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::contracts::{Anchor, Cue, CueKind, SoundTake, Take};
use crate::ids::{ChapterId, LineId, TakeId, Unit};
use crate::keys::{sha256, Hash32, Key, KeyBuilder};
use crate::steps::StepId;
use crate::store::{BlobKind, Store};
use crate::workspace::Workspace;

/// One file of a pool entry: the clip's bytes by hash and how it plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundFile {
    pub hash: Hash32,
    pub duration: f64,
    pub looped: bool,
    pub format: String,
}

/// One pooled sound: what it answers, how, and the files that play it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundEntry {
    pub id: String,
    pub mode: CueKind,
    pub tags: Vec<String>,
    pub negative_tags: Vec<String>,
    pub files: Vec<SoundFile>,
    pub level: Option<f64>,
    pub hold: Option<f64>,
}

/// Every pack's sound pool, merged by id (a later pack wins), with the
/// folders that hold their clips.
#[derive(Debug, Clone, Default)]
pub struct SoundPools {
    entries: BTreeMap<String, SoundEntry>,
    roots: Vec<PathBuf>,
}

impl SoundPools {
    /// Adds one pack's assets root for clip lookups.
    pub fn add_root(&mut self, root: PathBuf) {
        self.roots.push(root);
    }

    /// Adds an entry; an entry with the same id replaces the older one.
    pub fn add(&mut self, entry: SoundEntry) {
        self.entries.insert(entry.id.clone(), entry);
    }

    pub fn entries(&self) -> impl Iterator<Item = &SoundEntry> {
        self.entries.values()
    }

    /// The packs' assets folders, in pack order.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Every tag the pools carry, positive or negative: the cue vocabulary.
    pub fn vocabulary(&self) -> BTreeSet<String> {
        let mut tags = BTreeSet::new();
        for entry in self.entries.values() {
            tags.extend(entry.tags.iter().cloned());
            tags.extend(entry.negative_tags.iter().cloned());
        }
        tags
    }

    /// The tags a cue of `kind` can ask for, sorted.
    pub fn kind_tags(&self, kind: CueKind) -> Vec<String> {
        let mut tags = BTreeSet::new();
        for entry in self
            .entries
            .values()
            .filter(|entry| entry.mode == kind && !entry.files.is_empty())
        {
            tags.extend(entry.tags.iter().cloned());
        }
        tags.into_iter().collect()
    }

    /// `ctx.vocab.cue`: the tags each kind answers, as JSON, plus `all`: the
    /// whole cue vocabulary (positive and negative tags), the gate's list.
    pub fn cue_vocab(&self) -> Value {
        let mut out = Map::new();
        for (name, kind) in [
            ("bed", CueKind::Bed),
            ("hit", CueKind::Hit),
            ("music", CueKind::Music),
        ] {
            out.insert(name.to_owned(), json!({ "tags": self.kind_tags(kind) }));
        }
        out.insert(
            "all".to_owned(),
            json!({ "tags": self.vocabulary().into_iter().collect::<Vec<_>>() }),
        );
        Value::Object(out)
    }

    /// The pools' key: the canonical entries, so every change re-keys.
    pub fn key(&self) -> Key {
        let bytes = serde_json::to_vec(&self.entries).unwrap_or_default();
        KeyBuilder::new().text("SoundPools").field(&bytes).finish()
    }

    /// The entries that answer `cue`, before variety: the cue's kind, no
    /// negative tag in the way, at least one shared tag, the most shared.
    pub fn matches<'a>(
        &'a self,
        cue: &Cue,
        recent: &[String],
        window: usize,
    ) -> Vec<&'a SoundEntry> {
        let mut best = 0usize;
        let mut found: Vec<&SoundEntry> = Vec::new();
        for entry in self.entries.values() {
            if entry.mode != cue.kind || entry.files.is_empty() {
                continue;
            }
            if entry.tags.iter().any(|tag| cue.negative_tags.contains(tag)) {
                continue;
            }
            if entry.negative_tags.iter().any(|tag| cue.tags.contains(tag)) {
                continue;
            }
            let shared = entry
                .tags
                .iter()
                .filter(|tag| cue.tags.contains(tag))
                .count();
            if shared == 0 {
                continue;
            }
            if shared > best {
                best = shared;
                found.clear();
            }
            if shared == best {
                found.push(entry);
            }
        }
        if window > 0 && !recent.is_empty() {
            let start = recent.len().saturating_sub(window);
            let last = &recent[start..];
            let kept: Vec<&SoundEntry> = found
                .iter()
                .copied()
                .filter(|entry| !last.contains(&entry.id))
                .collect();
            if !kept.is_empty() {
                return kept;
            }
        }
        found
    }

    /// Rolls once among the candidates and once among the chosen entry's
    /// files, seeded from the chapter, the cue position and its tags. The
    /// workspace's avoids are added to the cue's negative tags; when they
    /// leave nothing, they are relaxed before the cue is called unmatched.
    pub fn choose<'a>(
        &'a self,
        chapter: ChapterId,
        position: usize,
        cue: &Cue,
        recent: &[String],
        window: usize,
        avoid: &[String],
    ) -> Option<(&'a SoundEntry, &'a SoundFile)> {
        let mut avoided = cue.clone();
        for tag in avoid {
            if !avoided.negative_tags.contains(tag) {
                avoided.negative_tags.push(tag.clone());
            }
        }
        let mut candidates = self.matches(&avoided, recent, window);
        if candidates.is_empty() {
            candidates = self.matches(cue, recent, window);
        }
        if candidates.is_empty() {
            return None;
        }
        let seed = seed(chapter, position, cue);
        let entry = candidates[(seed % candidates.len() as u64) as usize];
        let roll = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 33;
        let file = &entry.files[(roll % entry.files.len() as u64) as usize];
        Some((entry, file))
    }

    /// A cue's problem against the pools and, when given, a chapter's line
    /// ids. `None` when the cue resolves.
    pub fn cue_problem(&self, cue: &Cue, lines: Option<&BTreeSet<LineId>>) -> Option<String> {
        let vocabulary = self.vocabulary();
        for tag in cue.tags.iter().chain(cue.negative_tags.iter()) {
            if !vocabulary.contains(tag) {
                return Some(format!("has unknown tag {tag:?}"));
            }
        }
        if let (Some(lines), Anchor::Before { line }) = (lines, cue.anchor) {
            if !lines.contains(&line) {
                return Some(format!("names line {line}, which is not in this chapter"));
            }
        }
        if self.matches(cue, &[], 0).is_empty() {
            return Some("matches no pool entry".to_owned());
        }
        None
    }

    /// The clip bytes by hash, read from a pack's assets and checked.
    pub fn read_asset(&self, hash: &Hash32) -> Result<Vec<u8>, String> {
        for root in self.roots.iter().rev() {
            let path = root.join("files").join(hash.to_string());
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("reading {}: {e}", path.display())),
            };
            let got = sha256(&bytes);
            if got != *hash {
                return Err(format!("sound asset {hash} is {got}, not {hash}"));
            }
            return Ok(bytes);
        }
        Err(format!(
            "sound asset {hash} is not in any pack's assets/files"
        ))
    }

    /// Prepares the chosen file into its sound take: the bytes are verified
    /// and stored as an audio blob; the take id names the cue position.
    pub fn prepare(
        &self,
        store: &Store,
        chapter: ChapterId,
        position: usize,
        file: &SoundFile,
    ) -> Result<SoundTake, String> {
        let bytes = self.read_asset(&file.hash)?;
        let audio = store
            .put(BlobKind::Audio, &bytes)
            .map_err(|e| format!("{e:#}"))?;
        Ok(SoundTake {
            take: Take {
                id: TakeId::Sound {
                    chapter,
                    cue: position as u32,
                },
                audio,
                format: file.format.clone(),
                duration: file.duration,
            },
            asset: file.hash,
            level: 1.0,
            hold: None,
            looped: file.looped,
        })
    }
}

/// The unit one cue's sound take lives on.
pub fn take_unit(chapter: ChapterId, cue: u32) -> Unit {
    Unit::Take {
        id: TakeId::Sound { chapter, cue },
    }
}

/// Whether every cue of a chapter has a current sound take under `key`.
pub fn takes_current(ws: &Workspace, chapter: ChapterId, count: usize, key: &Key) -> bool {
    (1..=count).all(|cue| {
        ws.ledger()
            .latest(
                "SoundTake",
                &take_unit(chapter, cue as u32),
                Some(StepId::RenderSound),
            )
            .is_some_and(|record| record.key == *key)
    })
}

/// Seed for one pick: FNV-1a over the chapter, the cue position and its tags.
pub fn seed(chapter: ChapterId, position: usize, cue: &Cue) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |s: &str| {
        for b in s.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    eat(&chapter.to_string());
    eat(&position.to_string());
    eat(cue_kind_name(cue.kind));
    for tag in &cue.tags {
        eat(tag);
    }
    for tag in &cue.negative_tags {
        eat(tag);
    }
    h
}

pub fn cue_kind_name(kind: CueKind) -> &'static str {
    match kind {
        CueKind::Bed => "bed",
        CueKind::Hit => "hit",
        CueKind::Music => "music",
    }
}

/// Reads one pool entry from `assets/sounds.lua`.
pub fn parse_entry(index: usize, value: &Value) -> Result<SoundEntry, String> {
    let at = |why: String| format!("entry {index}: {why}");
    let object = value
        .as_object()
        .ok_or_else(|| at("not a table".to_owned()))?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| at("`id` is a non-empty string".to_owned()))?
        .to_owned();
    let mode = match object.get("mode").and_then(Value::as_str) {
        Some("bed") => CueKind::Bed,
        Some("hit") => CueKind::Hit,
        Some("music") => CueKind::Music,
        _ => return Err(at("`mode` is \"bed\", \"hit\" or \"music\"".to_owned())),
    };
    let tags = tag_list(object.get("tags"), "tags").map_err(at)?;
    let negative_tags = tag_list(object.get("negative_tags"), "negative_tags").map_err(at)?;
    let raw_files = object
        .get("files")
        .and_then(Value::as_array)
        .filter(|files| !files.is_empty())
        .ok_or_else(|| at("`files` is a non-empty list".to_owned()))?;
    let mut files = Vec::with_capacity(raw_files.len());
    for (k, file) in raw_files.iter().enumerate() {
        let file_at = |why: String| at(format!("file {}: {why}", k + 1));
        let file = file
            .as_object()
            .ok_or_else(|| file_at("not a table".to_owned()))?;
        let hash = file
            .get("hash")
            .and_then(Value::as_str)
            .ok_or_else(|| file_at("`hash` is 64 hex digits".to_owned()))?
            .parse::<Hash32>()
            .map_err(file_at)?;
        let duration = match file.get("duration").and_then(Value::as_f64) {
            Some(d) if d.is_finite() && d > 0.0 => d,
            _ => return Err(file_at("`duration` is a number above 0".to_owned())),
        };
        let looped = match file.get("looped") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(file_at("`looped` is true or false".to_owned())),
        };
        let format = match file.get("format") {
            None => "wav".to_owned(),
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            Some(_) => return Err(file_at("`format` is a name".to_owned())),
        };
        files.push(SoundFile {
            hash,
            duration,
            looped,
            format,
        });
    }
    let level = number_or_none(object.get("level"), "level").map_err(at)?;
    let hold = number_or_none(object.get("hold"), "hold").map_err(at)?;
    Ok(SoundEntry {
        id,
        mode,
        tags,
        negative_tags,
        files,
        level,
        hold,
    })
}

fn tag_list(value: Option<&Value>, field: &str) -> Result<Vec<String>, String> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(tag) if !tag.trim().is_empty() => out.push(tag.to_owned()),
                    _ => return Err(format!("`{field}` is a list of tag names")),
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!("`{field}` is a list of tag names")),
    }
}

fn number_or_none(value: Option<&Value>, field: &str) -> Result<Option<f64>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_f64() {
            Some(n) if n.is_finite() => Ok(Some(n)),
            _ => Err(format!("`{field}` is a number")),
        },
    }
}

/// Whether a relative path stays inside its origin.
pub fn relative_path(path: &str) -> bool {
    !path.starts_with('/')
        && Path::new(path).components().all(|part| {
            matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
}

#[cfg(test)]
mod tests;
