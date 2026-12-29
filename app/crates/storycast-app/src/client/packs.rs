//! Pack manifest fetching (R2), local store scanning, and lightweight Lua metadata extraction
//! (audio clip names/modes/tags/durations + Lua hook `point`/`summary`).

use super::*;
use std::collections::HashMap;

/// One file/element inside a pack manifest (either from R2 `manifest.json` or local store scan).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackFileItem {
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub remote_url: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub point: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

/// Detailed element list for a single pack (`<kind>/<id>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackDetail {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub files: Vec<PackFileItem>,
}

/// Fetches the public read-only `index.json` catalog from an R2 registry URL.
pub async fn fetch_live_registry(registry_url: &str) -> Result<Vec<CatalogEntry>> {
    let url = format!("{}/index.json", registry_url.trim_end_matches('/'));
    let http = Client::builder().timeout(Duration::from_secs(8)).build()?;
    let index: RegistryIndex = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?
        .error_for_status()?
        .json()
        .await?;
    Ok(index.packs)
}

/// Fetches `<registry_url>/<kind>/<id>/manifest.json` from R2 and enriches audio/Lua metadata.
pub async fn fetch_live_pack_detail(
    registry_url: &str,
    kind: bm_protocol::PackKind,
    id: &str,
) -> Result<PackDetail> {
    let root_url = registry_url.trim_end_matches('/');
    let url = format!("{root_url}/{}/{}/manifest.json", kind.as_str(), id);
    let http = Client::builder().timeout(Duration::from_secs(8)).build()?;
    let mut detail: PackDetail = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?
        .error_for_status()?
        .json()
        .await?;

    // All R2 pack files are content-addressed under `<registry_url>/blobs/<sha256>`.
    for f in &mut detail.files {
        if !f.sha256.is_empty() {
            f.remote_url = Some(format!("{root_url}/blobs/{}", f.sha256));
        }
    }

    // Fetch `manifest.lua` or `assets/sounds.lua` by blob hash to label audio clips with real names, modes, and tags.
    let mut audio_meta: HashMap<String, AudioLuaMeta> = HashMap::new();
    for meta_rel in ["manifest.lua", "assets/sounds.lua"] {
        if let Some(meta_url) = detail
            .files
            .iter()
            .find(|f| f.path == meta_rel)
            .and_then(|f| f.remote_url.clone())
        {
            if let Ok(resp) = http.get(&meta_url).send().await {
                if let Ok(text) = resp.text().await {
                    parse_audio_lua_catalog(&text, &mut audio_meta);
                }
            }
        }
    }
    apply_audio_meta(&mut detail.files, &audio_meta);

    // For small Lua hook files, fetch their blob to extract `point` and `summary` (capped at 24 files).
    let lua_indices: Vec<(usize, String)> = detail
        .files
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            (f.path.ends_with(".lua") && f.size <= 64 * 1024)
                .then(|| f.remote_url.clone().map(|u| (i, u)))
                .flatten()
        })
        .take(24)
        .collect();
    for (idx, lua_url) in lua_indices {
        if let Ok(resp) = http.get(&lua_url).send().await {
            if let Ok(text) = resp.text().await {
                let (pt, sum) = parse_lua_point_and_summary(&text);
                detail.files[idx].point = pt;
                detail.files[idx].summary = sum;
            }
        }
    }

    Ok(detail)
}

/// Scans a local store pack directory to list its files/elements off the UI thread.
pub fn scan_local_pack_detail(
    store_dir: &std::path::Path,
    kind: bm_protocol::PackKind,
    id: &str,
    version: &str,
) -> PackDetail {
    let base = match kind {
        bm_protocol::PackKind::Scripts => {
            let ver_dir = store_dir.join("library").join("scripts").join(id).join(version);
            if ver_dir.is_dir() {
                ver_dir
            } else {
                store_dir.join("library").join("scripts").join(id)
            }
        }
        _ => store_dir.join("origins").join(kind.as_str()).join(id),
    };
    let mut files = Vec::new();
    fn walk(root: &std::path::Path, cur: &std::path::Path, out: &mut Vec<PackFileItem>) {
        let Ok(rd) = std::fs::read_dir(cur) else {
            return;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let p = entry.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else if let Ok(meta) = entry.metadata() {
                let rel = p
                    .strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                let sha256 = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
                    .map(str::to_owned)
                    .unwrap_or_default();
                let (point, summary) = if rel.ends_with(".lua") && meta.len() <= 256 * 1024 {
                    std::fs::read_to_string(&p)
                        .map(|t| parse_lua_point_and_summary(&t))
                        .unwrap_or((None, None))
                } else {
                    (None, None)
                };
                out.push(PackFileItem {
                    path: rel,
                    size: meta.len(),
                    sha256,
                    local_path: Some(p.to_string_lossy().into_owned()),
                    remote_url: None,
                    display_name: None,
                    mode: None,
                    tags: Vec::new(),
                    duration: None,
                    point,
                    summary,
                });
            }
        }
    }
    if base.is_dir() {
        walk(&base, &base, &mut files);
        let mut audio_meta: HashMap<String, AudioLuaMeta> = HashMap::new();
        for meta_rel in ["manifest.lua", "assets/sounds.lua"] {
            if let Ok(text) = std::fs::read_to_string(base.join(meta_rel)) {
                parse_audio_lua_catalog(&text, &mut audio_meta);
            }
        }
        apply_audio_meta(&mut files, &audio_meta);
    }
    PackDetail {
        id: id.to_owned(),
        kind: kind.as_str().to_owned(),
        version: version.to_owned(),
        files,
    }
}

#[derive(Default)]
struct AudioLuaMeta {
    id: String,
    mode: Option<String>,
    tags: Vec<String>,
    duration: Option<f64>,
}

fn apply_audio_meta(files: &mut [PackFileItem], meta: &HashMap<String, AudioLuaMeta>) {
    for f in files {
        let key = if !f.sha256.is_empty() {
            f.sha256.as_str()
        } else {
            f.path
                .rsplit('/')
                .next()
                .and_then(|n| n.split('.').next())
                .unwrap_or("")
        };
        if let Some(m) = meta.get(key) {
            f.display_name = Some(m.id.clone());
            f.mode = m.mode.clone();
            f.tags = m.tags.clone();
            f.duration = m.duration;
        }
    }
}

/// Extracts `point = "..."` and `summary = "..."` from a Lua hook file.
fn parse_lua_point_and_summary(text: &str) -> (Option<String>, Option<String>) {
    let mut point = None;
    let mut summary = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if point.is_none() {
            if let Some(val) = extract_lua_str_field(trimmed, "point") {
                point = Some(val);
            }
        }
        if summary.is_none() {
            if let Some(val) = extract_lua_str_field(trimmed, "summary") {
                summary = Some(val);
            }
        }
        if point.is_some() && summary.is_some() {
            break;
        }
    }
    (point, summary)
}

/// Extracts per-hash `{ id, mode, tags, duration }` entries from voice `manifest.lua` or `assets/sounds.lua`.
fn parse_audio_lua_catalog(text: &str, out: &mut HashMap<String, AudioLuaMeta>) {
    for line in text.lines() {
        let Some(hash) = extract_lua_str_field(line, "hash") else {
            continue;
        };
        let Some(id) = extract_lua_str_field(line, "id") else {
            continue;
        };
        let mode = extract_lua_str_field(line, "mode").or_else(|| {
            if line.contains("clips =") {
                Some("voice".to_owned())
            } else {
                None
            }
        });
        let tags = extract_lua_tags(line);
        let duration = extract_lua_number_field(line, "duration");
        out.insert(
            hash,
            AudioLuaMeta {
                id,
                mode,
                tags,
                duration,
            },
        );
    }
}

fn extract_lua_str_field(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key} = \"");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn extract_lua_number_field(line: &str, key: &str) -> Option<f64> {
    let needle = format!("{key} = ");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    token.parse::<f64>().ok()
}

fn extract_lua_tags(line: &str) -> Vec<String> {
    let needle = "tags = {";
    let Some(start) = line.find(needle) else {
        return Vec::new();
    };
    let rest = &line[start + needle.len()..];
    let Some(end) = rest.find('}') else {
        return Vec::new();
    };
    let inside = &rest[..end];
    let mut tags = Vec::new();
    let mut cur = inside;
    while let Some(q1) = cur.find('"') {
        let after = &cur[q1 + 1..];
        let Some(q2) = after.find('"') else {
            break;
        };
        tags.push(after[..q2].to_owned());
        cur = &after[q2 + 1..];
    }
    tags
}
