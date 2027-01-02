//! One job anywhere: what a worker needs to run a step on a unit, and how
//! its result reaches the ledger (spec §9, §13).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
#[cfg(test)]
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

use crate::book::Book;
use crate::cache::Cache;
use crate::chain::Chain;
use crate::decl::decl;
use crate::failure::Failure;
#[cfg(test)]
use crate::failure::FailureKind;
use crate::ids::{TakeId, Unit};
use crate::keys::{sha256, Key};
use crate::ledger::{ArtifactRecord, LogEvent, LogKind, Status};
use crate::ops::{Op, OpClass};
use crate::runner::{lay, schedule, Laying, Outcome, Runner};
use crate::steps::StepId;
use crate::store::{BlobKind, Store};
use crate::wire::Entry;
use crate::workspace::Workspace;

/// What a job needs beside the code it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Packet {
    pub workspace: String,
    pub unit: Unit,
    pub step: StepId,
    /// The key the step writes under.
    pub key: Key,
    /// The ledger lines the job starts from.
    pub events: Vec<LogKind>,
    /// Every blob: the function files, the settings, the input, the book and the cast.
    pub entries: Vec<Entry>,
    /// Route health snapshot for model routing on the worker.
    #[serde(default)]
    pub route_health: Value,
}

/// How a job ended and what it wrote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub outcome: Outcome,
    /// The ledger lines the job appended, in order.
    pub events: Vec<LogKind>,
    /// What `ctx.log` said.
    pub logs: Vec<String>,
}

/// A blob's header and its bytes.
pub type Carried = (Entry, Vec<u8>);

/// Where the blobs of a packet are read from.
pub trait Source {
    fn blob(&self, entry: &Entry) -> Result<Vec<u8>>;

    /// Optional path to an already-verified on-disk blob, allowing hard-link
    /// or streaming copy into a job workspace without re-hashing in RAM.
    fn blob_path(&self, _entry: &Entry) -> Option<PathBuf> {
        None
    }
}

type FileHashEntry = (u64, Option<SystemTime>, crate::keys::Hash32);
type LlmBlobCache = Arc<RwLock<Vec<(crate::keys::Hash32, Vec<u8>)>>>;

/// Process-wide stat-validated hash cache for static bundle files so packing
/// hundreds of jobs doesn't re-read and re-hash unchanged scripts every time.
fn cached_file_entry(path: &Path) -> Result<(crate::keys::Hash32, u64)> {
    static CACHE: OnceLock<RwLock<HashMap<PathBuf, FileHashEntry>>> = OnceLock::new();
    let meta = fs::metadata(path).with_context(|| format!("stating {}", path.display()))?;
    let size = meta.len();
    let mtime = meta.modified().ok();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(map) = cache.read() {
        if let Some(&(c_size, c_mtime, hash)) = map.get(path) {
            if c_size == size && c_mtime == mtime {
                return Ok((hash, size));
            }
        }
    }
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let hash = sha256(&bytes);
    let actual_size = bytes.len() as u64;
    if let Ok(mut map) = cache.write() {
        if map.len() > 4096 {
            map.clear();
        }
        map.insert(path.to_path_buf(), (actual_size, mtime, hash));
    }
    Ok((hash, actual_size))
}

fn live_settings_from_bytes(
    bytes: &[u8],
    fallback: &crate::settings::Settings,
) -> crate::settings::Settings {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| crate::settings::Settings::from_json(v).ok())
        .unwrap_or_else(|| fallback.clone())
}

fn live_settings_from_dir(home: &Path) -> Option<crate::settings::Settings> {
    let bytes = fs::read(home.join("settings.json")).ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    crate::settings::Settings::from_json(val).ok()
}

/// The conductor's own blobs: the files from its disk, the rest from the store.
/// It borrows nothing, so it can be handed to another thread.
#[derive(Debug, Clone)]
pub struct AtHand {
    home: PathBuf,
    library: PathBuf,
    origins: PathBuf,
    root: Option<PathBuf>,
    store: Store,
    /// Small ring of recently served `(hash, bytes)` `llm` blobs so steady-state
    /// fetches hit RAM while mid-run settings/provider edits refresh on demand.
    llm_cache: LlmBlobCache,
}

impl AtHand {
    /// Keeps the workspace's folder, the library folder, and a store opened
    /// at the workspace's `store`.
    pub fn new(ws: &Workspace, library: &Path) -> AtHand {
        let origins = ws
            .root()
            .ok()
            .and_then(|home| home.parent().and_then(Path::parent))
            .map(|root| root.join("origins"))
            .unwrap_or_else(|| PathBuf::from("origins"));
        AtHand::with_origins(ws, library, &origins)
    }

    /// Keeps the model origins folder too, for a root that sets it elsewhere.
    pub fn with_origins(ws: &Workspace, library: &Path, origins: &Path) -> AtHand {
        let root = ws.root().ok().map(Path::to_path_buf);
        let mut initial = Vec::new();
        if let Some(root_dir) = root.as_deref() {
            if let Ok(Some(bytes)) =
                crate::provider::referenced_llm_json(root_dir, ws.settings())
            {
                initial.push((sha256(&bytes), bytes));
            }
        }
        AtHand {
            home: ws.dir().to_path_buf(),
            library: library.to_path_buf(),
            origins: origins.to_path_buf(),
            root,
            store: Store::open(&ws.dir().join("store")),
            llm_cache: Arc::new(RwLock::new(initial)),
        }
    }
}

impl Source for Cache {
    fn blob(&self, entry: &Entry) -> Result<Vec<u8>> {
        self.store().get(entry.kind, &entry.hash)
    }

    fn blob_path(&self, entry: &Entry) -> Option<PathBuf> {
        self.verified_path(entry.kind, &entry.hash)
    }
}

impl Source for AtHand {
    fn blob(&self, entry: &Entry) -> Result<Vec<u8>> {
        if entry.id == "llm" {
            if let Ok(cache) = self.llm_cache.read() {
                if let Some((_, bytes)) = cache.iter().find(|(h, _)| *h == entry.hash) {
                    return Ok(bytes.clone());
                }
            }
            if let Some(root_dir) = self.root.as_deref() {
                if let Some(settings) = live_settings_from_dir(&self.home) {
                    if let Some(bytes) =
                        crate::provider::referenced_llm_json(root_dir, &settings)?
                    {
                        let hash = sha256(&bytes);
                        if let Ok(mut cache) = self.llm_cache.write() {
                            if !cache.iter().any(|(h, _)| *h == hash) {
                                if cache.len() >= 8 {
                                    cache.remove(0);
                                }
                                cache.push((hash, bytes.clone()));
                            }
                        }
                        return Ok(bytes);
                    }
                }
            }
            if let Ok(cache) = self.llm_cache.read() {
                if let Some((_, bytes)) = cache.last() {
                    return Ok(bytes.clone());
                }
            }
            bail!("no active LLM provider bytes for this job");
        }
        match read_place(&entry.id, &self.library, &self.origins, &self.home)? {
            Some(path) if path.is_file() => {
                fs::read(&path).with_context(|| format!("reading {}", path.display()))
            }
            Some(_) if entry.id.ends_with("/.keep") => Ok(Vec::new()),
            Some(path) => fs::read(&path).with_context(|| format!("reading {}", path.display())),
            None => self.store.get(entry.kind, &entry.hash),
        }
    }
}

/// What `step` needs to run on `unit`: the blobs, the key and the ledger
/// lines it starts from.
#[allow(dead_code)]
pub fn packet(ws: &Workspace, chain: &Chain, unit: &Unit, step: StepId) -> Result<Packet> {
    packet_with(ws, chain, unit, step, None)
}

/// Like `packet`, with the conductor's current route health snapshot for model jobs.
pub fn packet_with(
    ws: &Workspace,
    chain: &Chain,
    unit: &Unit,
    step: StepId,
    health: Option<&crate::models::RouteHealth>,
) -> Result<Packet> {
    let laid = match lay(ws, chain, unit, step)? {
        Laying::Ready(laid) => laid,
        Laying::Waiting => {
            let missing = decl(step)
                .reads
                .iter()
                .find(|read| ws.ledger().current(read, unit).is_none());
            match missing {
                Some(read) => bail!("no {read} for {unit}"),
                None => bail!("{step} waits for what it reads on {unit}"),
            }
        }
        Laying::Unavailable => bail!("{step} cannot run in this build on {unit}"),
        Laying::Skipped(why) => bail!("{step} does not apply on {unit}: {why}"),
    };
    let key = laid.key;
    let mut entries = Vec::new();
    for source in chain.packages() {
        let mut files = Vec::new();
        files_under(&source.dir, &mut files)?;
        if files.is_empty() {
            let id = format!(
                "library/scripts/{}/{}/functions/.keep",
                source.name, source.version
            );
            push_entry(
                &mut entries,
                Entry {
                    kind: BlobKind::Bundle,
                    id,
                    hash: sha256(b""),
                    size: 0,
                },
            );
        }
        for path in files {
            let Some(under) = path.strip_prefix(&source.dir).ok() else {
                continue;
            };
            let id = format!(
                "library/scripts/{}/{}/{}",
                source.name,
                source.version,
                under.to_string_lossy()
            );
            let (hash, size) = cached_file_entry(&path)?;
            push_entry(
                &mut entries,
                Entry {
                    kind: BlobKind::Bundle,
                    id,
                    hash,
                    size,
                },
            );
        }
    }
    origins::add(ws, chain, step, unit, &mut entries)?;
    let settings_path = ws.dir().join("settings.json");
    let settings =
        fs::read(&settings_path).with_context(|| format!("reading {}", settings_path.display()))?;
    if crate::steps::kind(step) == crate::steps::Kind::Model {
        if let Ok(root) = ws.root() {
            let live_settings = live_settings_from_bytes(&settings, ws.settings());
            if let Some(bytes) = crate::provider::referenced_llm_json(root, &live_settings)? {
                push_entry(
                    &mut entries,
                    Entry {
                        kind: BlobKind::Text,
                        id: "llm".to_owned(),
                        hash: sha256(&bytes),
                        size: bytes.len() as u64,
                    },
                );
            }
        }
    }
    for folder in ["functions", "data"] {
        let mut files = Vec::new();
        files_under(&ws.dir().join(folder), &mut files)?;
        for path in files {
            let Some(under) = path.strip_prefix(ws.dir()).ok() else {
                continue;
            };
            let id = format!("workspace/{}", under.to_string_lossy());
            let (hash, size) = cached_file_entry(&path)?;
            push_entry(
                &mut entries,
                Entry {
                    kind: BlobKind::Bundle,
                    id,
                    hash,
                    size,
                },
            );
        }
    }
    push_entry(
        &mut entries,
        Entry {
            kind: BlobKind::Text,
            id: "settings".to_owned(),
            hash: sha256(&settings),
            size: settings.len() as u64,
        },
    );
    let row = decl(step);
    if row.all_parts {
        let Unit::Chapter { .. } = *unit else {
            bail!("{step} runs on a chapter")
        };
    } else {
        for read in row.reads.iter().chain(row.one_of.iter()) {
            let at = if matches!(*read, "Book" | "Bible" | "Cast") {
                Unit::Book
            } else {
                *unit
            };
            if let Some(record) = ws.ledger().current(read, &at) {
                add_blob(&mut entries, ws, read, record)?;
            }
        }
        if step == StepId::RenderCast {
            let book: Book = ws.tree()?;
            for chapter in book.chapters() {
                if let Some(record) = ws
                    .ledger()
                    .current("Script", &Unit::Chapter { id: chapter })
                {
                    add_blob(&mut entries, ws, "Script", record)?;
                }
            }
        }
        if matches!(step, StepId::RenderLines | StepId::RenderSpeak) {
            if let Some(record) = ws.ledger().current("TakeSpec", unit) {
                add_blob(&mut entries, ws, "TakeSpec", record)?;
            }
        }
        if step == StepId::MergeMix {
            let Unit::Chapter { id: chapter } = *unit else {
                bail!("merge.mix runs on a chapter")
            };
            let collected = crate::mix::collect(ws, chapter)
                .map_err(anyhow::Error::msg)?
                .context("merge.mix has no script or takes to carry")?;
            for record in &collected.records {
                add_blob(&mut entries, ws, &record.contract, record)?;
            }
        }
    }
    for contract in ["Book", "Bible", "Cast"] {
        if let Some(found) = ws.ledger().held(contract, &Unit::Book) {
            add_blob(&mut entries, ws, contract, found)?;
        }
    }
    let merge_chapter = if step == StepId::MergeMix {
        unit.chapter()
    } else {
        None
    };
    let bible_prev = if step == StepId::DigestBible {
        unit.chapter().and_then(|chapter| {
            let book: Book = ws.tree().ok()?;
            let chapters = book.chapters();
            let pos = chapters.iter().position(|id| *id == chapter)?;
            pos.checked_sub(1).map(|at| chapters[at])
        })
    } else {
        None
    };
    let active_parts: Option<Vec<crate::ids::PartId>> = if row.all_parts {
        unit.chapter()
            .and_then(|ch| crate::parts::current_parts(ws, chain, ch).all().map(|s| s.to_vec()))
    } else {
        None
    };
    let events: Vec<LogKind> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Artifact { record }
                if {
                    let excluded_stale_part = record.contract == "PreparedPart"
                        && active_parts.as_ref().is_some_and(|allowed| {
                            matches!(record.unit, Unit::Part { id } if !allowed.contains(&id))
                        });
                    !excluded_stale_part
                        && (record.unit == *unit
                            || record.unit == Unit::Book
                            || (row.all_parts
                                && crate::ledger::covers(std::slice::from_ref(unit), &record.unit))
                            || take_unit_of(unit, step, &record.unit)
                            || (step == StepId::DigestAttribution
                                && record.contract == "BibleChange"
                                && record.unit.chapter() == unit.chapter())
                            || (step == StepId::DigestBible
                                && (record.contract == "BibleChange"
                                    || (bible_prev.is_some()
                                        && record.unit.chapter() == bible_prev
                                        && matches!(
                                            record.contract.as_str(),
                                            "ChapterText" | "SourceText" | "PreparedPart"
                                        ))))
                            || (step == StepId::RenderCast
                                && record.contract == "Script"
                                && record.unit.chapter().is_some())
                            || (step == StepId::MergeMix
                                && merge_chapter.is_some()
                                && record.unit.chapter() == merge_chapter
                                && matches!(record.contract.as_str(), "Take" | "SoundTake")))
                } =>
            {
                Some(event.kind.clone())
            }
            LogKind::Verdict { unit: at, .. }
            | LogKind::Failed { unit: at, .. }
            | LogKind::Call { unit: at, .. }
                if at == unit =>
            {
                Some(event.kind.clone())
            }
            LogKind::Jump { unit: at, .. }
                if crate::ledger::covers(std::slice::from_ref(at), unit) =>
            {
                Some(event.kind.clone())
            }
            LogKind::Op {
                class: OpClass::Redo,
                op: Op::Redo { units, .. },
                ..
            } if crate::ledger::covers(units, unit)
                || (step == StepId::MergeMix
                    && merge_chapter.is_some()
                    && units.iter().any(|at| {
                        at.chapter() == merge_chapter && matches!(at, Unit::Take { .. })
                    })) =>
            {
                Some(event.kind.clone())
            }
            _ => None,
        })
        .collect();
    if row.all_parts {
        // Laying the parts in the job workspace needs the current upstream blobs.
        for event in &events {
            let LogKind::Artifact { record } = event else {
                continue;
            };
            if ws.ledger().current(&record.contract, &record.unit) == Some(record) {
                add_blob(&mut entries, ws, &record.contract, record)?;
            }
        }
    }
    Ok(Packet {
        workspace: ws.name().to_owned(),
        unit: *unit,
        step,
        key,
        events,
        entries,
        route_health: health
            .and_then(|snapshot| serde_json::to_value(snapshot).ok())
            .unwrap_or(Value::Null),
    })
}

/// Runs a packet against a workspace built for the job and dropped after it.
#[cfg(test)]
pub fn execute<S: Source>(packet: &Packet, source: &S) -> Result<(Done, Vec<Carried>)> {
    execute_with_origins(packet, source, None)
}

/// Runs a packet, linking local engine models and `.bm/bin` from `worker_origins`
/// so multi-GB weights never stream over the wire.
pub(crate) fn execute_with_origins<S: Source>(
    packet: &Packet,
    source: &S,
    worker_origins: Option<&Path>,
) -> Result<(Done, Vec<Carried>)> {
    // Keep job scratch dirs on disk beside the worker root instead of `/tmp`
    // (which is RAM-backed tmpfs on Linux).
    let temp = match worker_origins.and_then(Path::parent) {
        Some(worker_root) => {
            let tmp_base = worker_root.join(".bm").join("job-tmp");
            fs::create_dir_all(&tmp_base)
                .with_context(|| format!("creating {}", tmp_base.display()))?;
            tempfile::tempdir_in(&tmp_base)?
        }
        None => tempfile::tempdir()?,
    };
    let root = temp.path();
    let home = root.join("workspaces").join(&packet.workspace);
    fs::create_dir_all(&home)?;
    let store = Store::open(&home.join("store"));
    for entry in &packet.entries {
        if let Some(src_path) = source.blob_path(entry) {
            match place(&entry.id, root, &home)? {
                Some(path) => {
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent)
                            .with_context(|| format!("creating {}", parent.display()))?;
                    }
                    let read_only =
                        entry.id.starts_with("origins/") || entry.id.starts_with("library/");
                    if read_only {
                        link_or_copy(&src_path, &path)?;
                    } else {
                        fs::copy(&src_path, &path)
                            .with_context(|| format!("copying {}", path.display()))?;
                    }
                }
                None => {
                    let dest = store.path(entry.kind, &entry.hash);
                    if !dest.is_file() {
                        if let Some(parent) = dest.parent() {
                            fs::create_dir_all(parent)
                                .with_context(|| format!("creating {}", parent.display()))?;
                        }
                        link_or_copy(&src_path, &dest)?;
                    }
                }
            }
            continue;
        }
        let bytes = source.blob(entry)?;
        let got = sha256(&bytes);
        if got != entry.hash {
            bail!(
                "the blob {} is {got}, not the {} the packet names",
                entry.id,
                entry.hash
            );
        }
        match place(&entry.id, root, &home)? {
            Some(path) => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)
                        .with_context(|| format!("creating {}", parent.display()))?;
                }
                fs::write(&path, &bytes).with_context(|| format!("writing {}", path.display()))?;
            }
            None => {
                store.put(entry.kind, &bytes)?;
            }
        }
    }
    if let Some(local_origins) = worker_origins {
        link_worker_models(local_origins, root)?;
    }
    let mut ledger = String::new();
    for (at, kind) in packet.events.iter().enumerate() {
        let event = LogEvent {
            seq: at as u64 + 1,
            time: 0,
            kind: kind.clone(),
        };
        ledger.push_str(&serde_json::to_string(&event)?);
        ledger.push('\n');
    }
    fs::write(home.join("ledger.jsonl"), ledger)?;
    let (mut ws, chain) = schedule::open_for_step(
        temp.path(),
        &temp.path().join("library"),
        &packet.workspace,
        packet.step,
    )?;
    chain.set_route_health(packet.route_health.clone())?;
    let (outcome, logs) = {
        let mut runner = Runner::new(&mut ws, &chain)?;
        let outcome = runner.run(packet.step, &packet.unit)?;
        (outcome, runner.logs_out())
    };
    let events: Vec<LogKind> = ws.ledger().events()[packet.events.len()..]
        .iter()
        .map(|event| event.kind.clone())
        .collect();
    let mut carried: Vec<Carried> = Vec::new();
    for kind in &events {
        let LogKind::Artifact { record } = kind else {
            continue;
        };
        if carried.iter().any(|(entry, _)| entry.hash == record.hash) {
            continue;
        }
        let bytes = ws.store().get(BlobKind::Text, &record.hash)?;
        let entry = Entry {
            kind: BlobKind::Text,
            id: record.hash.to_string(),
            hash: record.hash,
            size: bytes.len() as u64,
        };
        carried.push((entry, bytes));
    }
    // What those artifacts refer to goes with them.
    for (entry, bytes) in carried.clone() {
        if entry.kind != BlobKind::Text {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let mut inside = Vec::new();
        crate::contracts::blob_refs(&value, &mut inside);
        for blob in inside {
            if carried.iter().any(|(seen, _)| seen.hash == blob.hash) {
                continue;
            }
            let bytes = ws.store().get(blob.kind, &blob.hash)?;
            let size = bytes.len() as u64;
            carried.push((
                Entry {
                    kind: blob.kind,
                    id: blob.hash.to_string(),
                    hash: blob.hash,
                    size,
                },
                bytes,
            ));
        }
    }
    let done = Done {
        outcome,
        events,
        logs,
    };
    Ok((done, carried))
}

/// Puts a job's result into the workspace: the blobs, then the ledger lines.
/// `false` when it came too late and nothing was written: the first accepted
/// attempt is the artifact (spec §9, §13).
pub fn publish(
    ws: &mut Workspace,
    packet: &Packet,
    done: &Done,
    blobs: &[Carried],
) -> Result<bool> {
    let writes = decl(packet.step)
        .writes
        .context("a job's step writes a contract")?;
    let sound_step = packet.step == StepId::RenderSound;
    let lines_step = packet.step == StepId::RenderLines;
    let speak_step = packet.step == StepId::RenderSpeak;
    let merge_step = packet.step == StepId::MergeMix;
    let chapter = packet.unit.chapter();
    let mut accepted: Vec<&ArtifactRecord> = Vec::new();
    for kind in &done.events {
        let LogKind::Artifact { record } = kind else {
            continue;
        };
        if record.status != Status::Accepted || record.step != Some(packet.step) {
            continue;
        }
        if sound_step {
            let Unit::Take {
                id:
                    TakeId::Sound {
                        chapter: at,
                        cue: _,
                    },
            } = record.unit
            else {
                continue;
            };
            if Some(at) != chapter {
                continue;
            }
            if record.contract != writes {
                bail!(
                    "render.sound published a {} instead of a SoundTake",
                    record.contract
                );
            }
            accepted.push(record);
        } else if lines_step || speak_step {
            let Unit::Take {
                id: id @ (TakeId::Title { .. } | TakeId::Line { .. }),
            } = record.unit
            else {
                continue;
            };
            if Some(id.chapter()) != chapter {
                continue;
            }
            accepted.push(record);
        } else if merge_step {
            if record.unit != packet.unit {
                continue;
            }
            if record.contract != "ChapterAudio"
                && record.contract != "CueSheet"
                && record.contract != "ScoreSheet"
            {
                bail!(
                    "merge.mix published a {} instead of ChapterAudio, ScoreSheet, and CueSheet",
                    record.contract
                );
            }
            accepted.push(record);
        } else if record.unit == packet.unit {
            accepted.push(record);
        }
    }
    if !lines_step && accepted.iter().any(|record| record.key != packet.key) {
        bail!("the job published an artifact under another key");
    }
    if merge_step {
        let audio = accepted
            .iter()
            .filter(|record| record.contract == "ChapterAudio")
            .count();
        let sheet = accepted
            .iter()
            .filter(|record| record.contract == "CueSheet")
            .count();
        let score = accepted
            .iter()
            .filter(|record| record.contract == "ScoreSheet")
            .count();
        if !accepted.is_empty() && (sheet != 1 || audio > 1 || score > 1 || (audio == 0 && score == 0)) {
            bail!(
                "merge.mix published {audio} ChapterAudio, {score} ScoreSheet, and {sheet} CueSheet"
            );
        }
    }
    let same = accepted.iter().any(|record| record.key == packet.key);
    let late = if sound_step {
        match (same, chapter) {
            (true, Some(chapter)) => {
                let count = cue_count_of(ws, chapter)?;
                crate::sounds::takes_current(ws, chapter, count, &packet.key)
            }
            _ => false,
        }
    } else if lines_step {
        !accepted.is_empty()
            && accepted.iter().all(|record| {
                ws.ledger()
                    .latest(writes, &record.unit, Some(packet.step))
                    .is_some_and(|current| current.key == record.key)
            })
    } else if merge_step {
        same && ["ChapterAudio", "CueSheet"].iter().all(|contract| {
            ws.ledger()
                .latest(contract, &packet.unit, Some(packet.step))
                .is_some_and(|record| record.key == packet.key)
        })
    } else {
        same && ws
            .ledger()
            .latest(writes, &packet.unit, Some(packet.step))
            .is_some_and(|record| record.key == packet.key)
    };
    if late {
        return Ok(false);
    }
    for (entry, bytes) in blobs {
        let got = sha256(bytes);
        if got != entry.hash {
            bail!("a blob arrived as {got}, not {}", entry.hash);
        }
        ws.store().put(entry.kind, bytes)?;
    }
    if merge_step && !accepted.is_empty() {
        let record = accepted
            .iter()
            .find(|record| record.contract == "ChapterAudio")
            .expect("one accepted ChapterAudio was checked above");
        let audio: crate::contracts::ChapterAudio = ws.store().get_json(&record.hash)?;
        let bytes = ws.store().get(BlobKind::Audio, &audio.audio.hash)?;
        crate::mix::write_output(ws, audio.chapter, &bytes)?;
    }
    // The conductor is the one writer of the Book: it lays the tree it was
    // handed over the one the book has (spec §9, §10).
    let mut events: Vec<LogKind> = Vec::with_capacity(done.events.len());
    for kind in &done.events {
        let LogKind::Artifact { record } = kind else {
            events.push(kind.clone());
            continue;
        };
        if record.status == Status::Accepted
            && record.contract == "Book"
            && record.unit == Unit::Book
            && record.step.is_some()
        {
            let found: Book = ws.store().get_json(&record.hash)?;
            let merged = Book::reconcile(Some(&ws.tree()?), found);
            let mut record = record.clone();
            record.hash = ws.store().put_json(&merged)?;
            events.push(LogKind::Artifact { record });
            continue;
        }
        events.push(kind.clone());
    }
    for kind in &events {
        ws.ledger_mut().append(kind.clone())?;
    }
    Ok(true)
}

/// The result of a job that failed as a whole, before any attempt: the
/// failure is recorded, and the job's outcome is that failure.
pub fn failed(packet: &Packet, failure: Failure) -> Done {
    Done {
        outcome: Outcome::Fail(failure.clone()),
        events: vec![LogKind::Failed {
            failure,
            unit: packet.unit,
            key: packet.key,
        }],
        logs: Vec::new(),
    }
}

/// The result of a job that broke before it could run: a config failure,
/// which stops the run.
#[cfg(test)]
pub fn broke(packet: &Packet, why: impl fmt::Display) -> Done {
    let failure = Failure::new(
        FailureKind::Config,
        "job_broke",
        why.to_string(),
        packet.step,
        0,
    );
    failed(packet, failure)
}

/// Whether `at` is one of the chapter's take units for a take-producing step.
fn take_unit_of(unit: &Unit, step: StepId, at: &Unit) -> bool {
    let (Unit::Chapter { id: chapter }, Unit::Take { id }) = (*unit, *at) else {
        return false;
    };
    match step {
        StepId::RenderSound => matches!(id, TakeId::Sound { chapter: at, .. } if chapter == at),
        StepId::RenderLines | StepId::RenderSpeak => {
            matches!(id, TakeId::Title { .. } | TakeId::Line { .. }) && id.chapter() == chapter
        }
        _ => false,
    }
}

/// Links local engine model weights and `.bm/bin` into a job's temp root so
/// multi-GB weights stay on the worker instead of streaming over the wire.
fn link_worker_models(local_origins: &Path, temp_root: &Path) -> Result<()> {
    let temp_engines = temp_root.join("origins").join("engines");
    if temp_engines.is_dir() {
        for entry in fs::read_dir(&temp_engines)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let dest_models = path.join("models");
            if dest_models.exists() {
                continue;
            }
            let src_models = local_origins
                .join("engines")
                .join(entry.file_name())
                .join("models");
            if src_models.is_dir() {
                let target = fs::canonicalize(&src_models)?;
                link_dir(&target, &dest_models)?;
            }
        }
    }
    if let Some(worker_root) = local_origins.parent() {
        let src_bin = worker_root.join(".bm").join("bin");
        let dest_bin = temp_root.join(".bm").join("bin");
        if src_bin.is_dir() && !dest_bin.exists() {
            if let Some(parent) = dest_bin.parent() {
                fs::create_dir_all(parent)?;
            }
            let target = fs::canonicalize(&src_bin)?;
            link_dir(&target, &dest_bin)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn link_dir(src: &Path, dst: &Path) -> Result<()> {
    std::os::unix::fs::symlink(src, dst)
        .with_context(|| format!("linking {} -> {}", dst.display(), src.display()))
}

#[cfg(windows)]
fn link_dir(src: &Path, dst: &Path) -> Result<()> {
    std::os::windows::fs::symlink_dir(src, dst)
        .with_context(|| format!("linking {} -> {}", dst.display(), src.display()))
}

fn link_or_copy(src: &Path, dst: &Path) -> Result<()> {
    if fs::hard_link(src, dst).is_ok() {
        return Ok(());
    }
    fs::copy(src, dst).with_context(|| format!("copying {}", dst.display()))?;
    Ok(())
}

fn place(id: &str, root: &Path, home: &Path) -> Result<Option<PathBuf>> {
    let bad = || anyhow::anyhow!("{id:?} is not a place a job's file may go");
    if id.starts_with('/')
        || Path::new(id)
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(bad());
    }
    if id == "settings" {
        return Ok(Some(home.join("settings.json")));
    }
    if id == "llm" {
        return Ok(Some(root.join(".bm").join("llm.json")));
    }
    if let Some(rest) = id.strip_prefix("library/") {
        if rest.starts_with('/') {
            return Err(bad());
        }
        return Ok(Some(root.join("library").join(rest)));
    }
    if let Some(rest) = id.strip_prefix("origins/") {
        if rest.starts_with('/') {
            return Err(bad());
        }
        return Ok(Some(root.join("origins").join(rest)));
    }
    if let Some(rest) = id.strip_prefix("workspace/") {
        if rest.starts_with('/') {
            return Err(bad());
        }
        return Ok(Some(home.join(rest)));
    }
    Ok(None)
}

/// Where a packet blob is read from on the conductor's disk: the library, the
/// workspace, its origins or its settings file.
fn read_place(id: &str, library: &Path, origins: &Path, home: &Path) -> Result<Option<PathBuf>> {
    let bad = || anyhow::anyhow!("{id:?} is not a place a job's file may go");
    if id.starts_with('/')
        || Path::new(id)
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(bad());
    }
    if id == "settings" {
        return Ok(Some(home.join("settings.json")));
    }
    if id == "llm" {
        let root = home
            .parent()
            .and_then(Path::parent)
            .unwrap_or(home);
        return Ok(Some(root.join(".bm").join("llm.json")));
    }
    if let Some(rest) = id.strip_prefix("library/") {
        if rest.starts_with('/') {
            return Err(bad());
        }
        return Ok(Some(library.join(rest)));
    }
    if let Some(rest) = id.strip_prefix("origins/") {
        if rest.starts_with('/') {
            return Err(bad());
        }
        return Ok(Some(origins.join(rest)));
    }
    if let Some(rest) = id.strip_prefix("workspace/") {
        if rest.starts_with('/') {
            return Err(bad());
        }
        return Ok(Some(home.join(rest)));
    }
    Ok(None)
}

// Two files may hold the same bytes: each has its own id, so the id is what
// tells them apart.
fn push_entry(entries: &mut Vec<Entry>, entry: Entry) {
    if entries
        .iter()
        .any(|seen| seen.kind == entry.kind && seen.id == entry.id)
    {
        return;
    }
    entries.push(entry);
}

/// How many cues the chapter's current `SoundCues` holds.
fn cue_count_of(ws: &Workspace, chapter: crate::ids::ChapterId) -> Result<usize> {
    let record = ws
        .ledger()
        .current("SoundCues", &Unit::Chapter { id: chapter })
        .context("render.sound needs a SoundCues")?;
    let cues: crate::contracts::SoundCues = ws.store().get_json(&record.hash)?;
    Ok(cues.cues.len())
}

fn add_blob(
    entries: &mut Vec<Entry>,
    ws: &Workspace,
    contract: &str,
    record: &ArtifactRecord,
) -> Result<()> {
    let hash = record.hash;
    let path = ws.store().path(BlobKind::Text, &hash);
    let size = fs::metadata(&path)
        .map_err(|_| anyhow::anyhow!("the blob {hash} of {contract} is missing"))?
        .len();
    push_entry(
        entries,
        Entry {
            kind: BlobKind::Text,
            id: hash.to_string(),
            hash,
            size,
        },
    );
    // A job carries what its input refers to: the pages inside a RawPage.
    let value: serde_json::Value = ws.store().get_json(&hash)?;
    let mut inside = Vec::new();
    crate::contracts::blob_refs(&value, &mut inside);
    for blob in inside {
        let path = ws.store().path(blob.kind, &blob.hash);
        let size = fs::metadata(&path)
            .map_err(|_| {
                anyhow::anyhow!(
                    "the blob {} that {contract} refers to is missing",
                    blob.hash
                )
            })?
            .len();
        push_entry(
            entries,
            Entry {
                kind: blob.kind,
                id: blob.hash.to_string(),
                hash: blob.hash,
                size,
            },
        );
    }
    Ok(())
}

/// Every file under `dir`, sorted, for the pack assets a job carries.
fn files_under(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    let mut entries = entries.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_type()?.is_dir() {
            files_under(&entry.path(), out)?;
        } else {
            out.push(entry.path());
        }
    }
    Ok(())
}

mod origins;

#[cfg(test)]
mod tests;
