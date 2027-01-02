use std::collections::BTreeSet;

use super::*;
use crate::decl::OriginNeed;

fn add_dir(folder: &str, name: &str, dir: &Path, entries: &mut Vec<Entry>) -> Result<()> {
    let mut files = Vec::new();
    files_under(dir, &mut files)?;
    for path in files {
        let Some(under) = path.strip_prefix(dir).ok() else {
            continue;
        };
        if folder == "engines"
            && under
                .components()
                .next()
                .is_some_and(|c| {
                    let s = c.as_os_str();
                    s == "cache" || s == "models" || s == "runtime" || s == "weights"
                })
        {
            continue;
        }
        let id = format!("origins/{folder}/{name}/{}", under.to_string_lossy());
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        push_entry(
            entries,
            Entry {
                kind: BlobKind::Bundle,
                id,
                hash: sha256(&bytes),
                size: bytes.len() as u64,
            },
        );
    }
    Ok(())
}

fn add_file(folder: &str, name: &str, dir: &Path, path: &Path, entries: &mut Vec<Entry>) -> Result<()> {
    let Some(under) = path.strip_prefix(dir).ok() else {
        return Ok(());
    };
    let id = format!("origins/{folder}/{name}/{}", under.to_string_lossy());
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    push_entry(
        entries,
        Entry {
            kind: BlobKind::Bundle,
            id,
            hash: sha256(&bytes),
            size: bytes.len() as u64,
        },
    );
    Ok(())
}

fn matched_sound_hashes(ws: &Workspace, chain: &Chain, unit: &Unit) -> Option<BTreeSet<String>> {
    let record = ws.ledger().current("SoundCues", unit)?;
    let cues: crate::contracts::SoundCues = ws.store().get_json(&record.hash).ok()?;
    let mut hashes = BTreeSet::new();
    for cue in &cues.cues {
        for entry in chain.sounds().matches(cue) {
            for file in &entry.files {
                hashes.insert(file.hash.to_string());
            }
        }
    }
    Some(hashes)
}

fn matched_voice_hashes(ws: &Workspace, chain: &Chain, unit: &Unit) -> Option<BTreeSet<String>> {
    let record = ws.ledger().current("TakeSpec", unit)?;
    let spec: crate::contracts::TakeSpec = ws.store().get_json(&record.hash).ok()?;
    if let Some(engine) = chain.engine() {
        if let Some(hashes) = engine.voice_clip_hashes(&spec.voice) {
            return Some(hashes);
        }
    }
    let catalog = crate::engine::voice_pack::catalog(chain.origins_root(), ws.settings()).ok()?;
    let found = catalog.into_iter().find(|v| v.id == spec.voice)?;
    Some(found.clips.into_iter().map(|c| c.hash).collect())
}

/// Adds only the origin files declared by `decl(step).origins`.
pub(super) fn add(
    ws: &Workspace,
    chain: &Chain,
    step: StepId,
    unit: &Unit,
    entries: &mut Vec<Entry>,
) -> Result<()> {
    let needs = decl(step).origins;
    let origins = chain.origins_root();
    let settings = ws.settings();
    // Chain::load() always reads configured adapter and pack manifests on workers.
    for origin in crate::origins::adapters(origins, settings)? {
        add_dir("adapters", &origin.name, &origin.dir, entries)?;
    }
    let want_clips = needs.contains(&OriginNeed::SoundClips);
    let matched = if want_clips {
        matched_sound_hashes(ws, chain, unit)
    } else {
        None
    };
    for origin in crate::origins::packs(origins, settings)? {
        let mut files = Vec::new();
        files_under(&origin.dir, &mut files)?;
        for path in files {
            let Ok(under) = path.strip_prefix(&origin.dir) else {
                continue;
            };
            let rel = under.to_string_lossy();
            let is_clip = rel.contains("assets/files/");
            if is_clip {
                if !want_clips {
                    continue;
                }
                if let Some(allowed) = &matched {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if !allowed.contains(name) {
                        continue;
                    }
                }
            }
            add_file("packs", &origin.name, &origin.dir, &path, entries)?;
        }
    }
    if needs.contains(&OriginNeed::Engine) {
        if let Some(origin) = crate::origins::engine(origins, settings)? {
            add_dir("engines", &origin.name, &origin.dir, entries)?;
        }
    }
    if needs.contains(&OriginNeed::Voices) {
        let matched_voices = if step == StepId::RenderSpeak {
            matched_voice_hashes(ws, chain, unit)
        } else {
            None
        };
        for origin in crate::origins::voice_packs(origins, settings)? {
            let mut files = Vec::new();
            files_under(&origin.dir, &mut files)?;
            for path in files {
                let Ok(under) = path.strip_prefix(&origin.dir) else {
                    continue;
                };
                let is_clip = under
                    .components()
                    .next()
                    .is_some_and(|c| c.as_os_str() == "clips");
                if is_clip {
                    if let Some(allowed) = &matched_voices {
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                        if !allowed.contains(name) {
                            continue;
                        }
                    }
                }
                add_file("voices", &origin.name, &origin.dir, &path, entries)?;
            }
        }
    }
    Ok(())
}
