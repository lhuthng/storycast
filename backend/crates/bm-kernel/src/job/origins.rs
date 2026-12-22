use super::*;

/// Adds the origin files a job needs: engines, adapters, voice packs and bound
/// sound packs.
pub(super) fn add(ws: &Workspace, chain: &Chain, entries: &mut Vec<Entry>) -> Result<()> {
    let origins = chain.origins_root();
    let settings = ws.settings();
    let engines: Vec<(String, PathBuf)> = crate::origins::engine(origins, settings)?
        .into_iter()
        .chain(crate::origins::provider(origins, settings)?)
        .map(|origin| (origin.name, origin.dir))
        .collect();
    let adapters: Vec<(String, PathBuf)> = crate::origins::adapters(origins, settings)?
        .into_iter()
        .map(|origin| (origin.name, origin.dir))
        .collect();
    let voice_packs: Vec<(String, PathBuf)> = crate::origins::voice_packs(origins, settings)?
        .into_iter()
        .map(|origin| (origin.name, origin.dir))
        .collect();
    let packs: Vec<(String, PathBuf)> = crate::origins::packs(origins, settings)?
        .into_iter()
        .map(|origin| (origin.name, origin.dir))
        .collect();
    for (folder, found) in [
        ("engines", engines),
        ("adapters", adapters),
        ("voices", voice_packs),
        ("packs", packs),
    ] {
        for (name, dir) in found {
            let mut files = Vec::new();
            files_under(&dir, &mut files)?;
            for path in files {
                let Some(under) = path.strip_prefix(&dir).ok() else {
                    continue;
                };
                let id = format!("origins/{folder}/{name}/{}", under.to_string_lossy());
                let bytes =
                    fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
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
        }
    }
    Ok(())
}
