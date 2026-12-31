//! Read-only R2 registry client: scans local packs, merges against the catalog,
//! fetches `index.json` with an ETag cache and offline fallback, caches preview
//! clips by hash, and builds an initial index from a local store.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use bm_protocol::{CatalogEntry, MergedPack, PackKind, PackStatus, RegistryIndex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::NamedTempFile;

mod bundle;
mod install;
pub use bundle::{stage_store, StageReport};
pub use install::InstallReport;

use crate::host;
use crate::keys::{sha256, Hash32};
use crate::library::{Library, Package};
use crate::lua::{Limits, Vm};

const INDEX_FILE: &str = "index.json";
const META_FILE: &str = "index.meta.json";

/// A catalog fetch and how it was answered: network, not-modified, or cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedIndex {
    pub index: RegistryIndex,
    pub etag: Option<String>,
    /// True when the network failed or answered non-success and the cache was used.
    pub offline: bool,
}

impl FetchedIndex {
    pub fn index(&self) -> &RegistryIndex {
        &self.index
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CacheMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

/// A client for one registry endpoint rooted at a local store directory.
#[derive(Debug, Clone)]
pub struct Registry {
    store_dir: PathBuf,
    registry_url: String,
    client: reqwest::blocking::Client,
}

impl Registry {
    pub fn new(store_dir: impl Into<PathBuf>, registry_url: impl Into<String>) -> Registry {
        let registry_url = registry_url.into().trim_end_matches('/').to_owned();
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("bm/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Registry {
            store_dir: store_dir.into(),
            registry_url,
            client,
        }
    }

    pub fn store_dir(&self) -> &Path {
        &self.store_dir
    }

    pub fn registry_url(&self) -> &str {
        &self.registry_url
    }

    /// The registry cache directory: `<store>/cache/registry/`.
    pub fn cache_dir(&self) -> PathBuf {
        self.store_dir.join("cache").join("registry")
    }

    /// The cached root catalog: `<store>/cache/registry/index.json`.
    pub fn cached_index_path(&self) -> PathBuf {
        self.cache_dir().join(INDEX_FILE)
    }

    fn meta_path(&self) -> PathBuf {
        self.cache_dir().join(META_FILE)
    }

    pub fn index_url(&self) -> String {
        format!("{}/index.json", self.registry_url)
    }

    pub fn preview_url(&self, hash: &Hash32) -> String {
        format!("{}/blobs/{hash}", self.registry_url)
    }

    /// The preview clip cache root: `<store>/cache/previews/`.
    pub fn preview_cache_dir(&self) -> PathBuf {
        self.store_dir.join("cache").join("previews")
    }

    /// Where one preview clip is cached, named by its SHA-256 hash.
    pub fn preview_path(&self, hash: &Hash32) -> PathBuf {
        self.preview_cache_dir().join(hash.to_string())
    }

    /// Scans this store's origins and script library into catalog entries.
    pub fn scan_local(&self) -> Result<Vec<CatalogEntry>> {
        scan_store(&self.store_dir)
    }

    /// Builds a catalog index from this store's local packs.
    pub fn local_index(&self) -> Result<RegistryIndex> {
        build_index(&self.store_dir)
    }

    /// Fetches `index.json` using the cached ETag, falling back to the cached
    /// index when the registry is unreachable.
    pub fn fetch_index(&self) -> Result<RegistryIndex> {
        Ok(self.fetch_index_with_meta()?.index)
    }

    pub fn fetch_index_with_meta(&self) -> Result<FetchedIndex> {
        let url = self.index_url();
        let cached_path = self.cached_index_path();
        let cached_exists = cached_path.is_file();
        let meta = self.read_meta();
        let same_url = meta.url.as_deref() == Some(self.registry_url.as_str());
        let conditional = (cached_exists && same_url).then(|| meta.etag.clone()).flatten();
        let mut request = self.client.get(&url);
        if let Some(etag) = conditional.as_deref() {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        match request.send() {
            Ok(response) => {
                let status = response.status();
                let etag = response
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                if status == reqwest::StatusCode::NOT_MODIFIED {
                    let index = self.read_cached_index()?.ok_or_else(|| {
                        anyhow!(
                            "{url} answered 304 but no cached index is at {}",
                            cached_path.display()
                        )
                    })?;
                    return Ok(FetchedIndex {
                        index,
                        etag: etag.or(conditional),
                        offline: false,
                    });
                }
                if status.is_success() {
                    let bytes = response
                        .bytes()
                        .with_context(|| format!("reading {url}"))?;
                    let index: RegistryIndex = serde_json::from_slice(&bytes)
                        .with_context(|| format!("parsing {url}"))?;
                    self.write_cache(&index, etag.as_deref())?;
                    return Ok(FetchedIndex {
                        index,
                        etag,
                        offline: false,
                    });
                }
                self.fallback_cached(format!("{url} answered {status}"))
            }
            Err(error) => self.fallback_cached(format!("fetching {url}: {error}")),
        }
    }

    /// Merges this store's local packs against the fetched (or cached) index.
    pub fn merged(&self) -> Result<Vec<MergedPack>> {
        let fetched = self.fetch_index_with_meta()?;
        self.merged_against(&fetched.index)
    }

    /// Merges this store's local packs against an index already in hand.
    pub fn merged_against(&self, index: &RegistryIndex) -> Result<Vec<MergedPack>> {
        let local = self.scan_local()?;
        Ok(merge_index(index, &local))
    }

    /// Returns one preview clip, caching it by SHA-256 in the preview cache.
    pub fn fetch_preview(&self, hash: &Hash32) -> Result<Vec<u8>> {
        let path = self.preview_path(hash);
        match fs::read(&path) {
            Ok(bytes) if sha256(&bytes) == *hash => return Ok(bytes),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("reading cached preview {}", path.display()))
            }
        }
        let url = self.preview_url(hash);
        let response = self
            .client
            .get(&url)
            .send()
            .with_context(|| format!("fetching preview {url}"))?;
        if !response.status().is_success() {
            bail!("{url} answered {}", response.status());
        }
        let bytes = response
            .bytes()
            .with_context(|| format!("reading preview {url}"))?
            .to_vec();
        let got = sha256(&bytes);
        if got != *hash {
            bail!("preview {url} arrived as {got}, not {hash}");
        }
        write_atomic(&path, &bytes)?;
        Ok(bytes)
    }

    fn read_meta(&self) -> CacheMeta {
        fs::read(self.meta_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn read_cached_index(&self) -> Result<Option<RegistryIndex>> {
        let path = self.cached_index_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("reading cached {}", path.display()))
            }
        };
        let index = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing cached {}", path.display()))?;
        Ok(Some(index))
    }

    fn write_cache(&self, index: &RegistryIndex, etag: Option<&str>) -> Result<()> {
        let dir = self.cache_dir();
        let mut body = serde_json::to_vec_pretty(index)?;
        body.push(b'\n');
        write_atomic(&dir.join(INDEX_FILE), &body)?;
        let meta = CacheMeta {
            etag: etag.map(str::to_owned),
            url: Some(self.registry_url.clone()),
        };
        write_atomic(&dir.join(META_FILE), &serde_json::to_vec(&meta)?)?;
        Ok(())
    }

    fn fallback_cached(&self, reason: String) -> Result<FetchedIndex> {
        match self.read_cached_index() {
            Ok(Some(index)) => {
                let etag = self.read_meta().etag;
                Ok(FetchedIndex {
                    index,
                    etag,
                    offline: true,
                })
            }
            Ok(None) => Err(anyhow!(
                "{reason}; no cached index at {}",
                self.cached_index_path().display()
            )),
            Err(error) => Err(anyhow!("{reason}; cached index unreadable: {error:#}")),
        }
    }
}

/// Scans a store directory's origins and script library into catalog entries.
pub fn scan_store(store_dir: &Path) -> Result<Vec<CatalogEntry>> {
    let origins = store_dir.join("origins");
    let mut entries = Vec::new();
    for kind in [
        PackKind::Voices,
        PackKind::Packs,
        PackKind::Adapters,
        PackKind::Engines,
    ] {
        for (id, dir) in subdirs(&origins.join(kind.as_str()))? {
            if let Some(entry) = scan_origin(kind, &id, &dir)? {
                entries.push(entry);
            }
        }
    }
    entries.extend(scan_scripts(&store_dir.join("library"))?);
    entries.sort_by(|a, b| (a.kind, a.id.as_str()).cmp(&(b.kind, b.id.as_str())));
    Ok(entries)
}

/// Builds a `RegistryIndex` from a local store directory for an initial publish.
pub fn build_index(store_dir: &Path) -> Result<RegistryIndex> {
    Ok(RegistryIndex {
        packs: scan_store(store_dir)?,
    })
}

/// Merges local and remote catalog entries, computing each pair's status.
pub fn merge_index(index: &RegistryIndex, local: &[CatalogEntry]) -> Vec<MergedPack> {
    let mut remotes: BTreeMap<(PackKind, String), &CatalogEntry> = BTreeMap::new();
    for entry in &index.packs {
        remotes.insert((entry.kind, entry.id.clone()), entry);
    }
    let mut locals: BTreeMap<(PackKind, String), &CatalogEntry> = BTreeMap::new();
    for entry in local {
        locals.insert((entry.kind, entry.id.clone()), entry);
    }
    let keys: BTreeSet<(PackKind, String)> = remotes
        .keys()
        .chain(locals.keys())
        .cloned()
        .collect();
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let (entry, status) = match (remotes.get(&key).copied(), locals.get(&key).copied()) {
            (Some(remote), Some(local)) => (remote.clone(), status_for(local, remote)),
            (Some(remote), None) => (remote.clone(), PackStatus::RemoteOnly),
            (None, Some(local)) => (local.clone(), PackStatus::LocalOnly),
            (None, None) => continue,
        };
        out.push(MergedPack { entry, status });
    }
    out
}

fn status_for(local: &CatalogEntry, remote: &CatalogEntry) -> PackStatus {
    let both_hashed = !local.manifest_hash.is_empty() && !remote.manifest_hash.is_empty();
    if both_hashed {
        if local.manifest_hash == remote.manifest_hash {
            return PackStatus::Installed;
        }
    } else if local.version == remote.version {
        return PackStatus::Installed;
    }
    if local.version == remote.version {
        PackStatus::LocalModified
    } else if version_cmp(&remote.version, &local.version) == Ordering::Greater {
        PackStatus::UpdateAvailable
    } else {
        PackStatus::LocalModified
    }
}

fn scan_origin(kind: PackKind, id: &str, dir: &Path) -> Result<Option<CatalogEntry>> {
    let manifest_name = match kind {
        PackKind::Engines => "model.lua",
        _ => "manifest.lua",
    };
    let manifest = dir.join(manifest_name);
    if !manifest.is_file() {
        return Ok(None);
    }
    let table = read_lua_table(&manifest)?;
    let name = field_str(&table, "name").unwrap_or_else(|| id.to_owned());
    let version = field_str(&table, "version").unwrap_or_else(|| "1.0.0".to_owned());
    let language = match kind {
        PackKind::Engines => field_str(&table, "language").or_else(|| first_runtime_language(&table)),
        _ => field_str(&table, "language"),
    };
    let mut tags = field_string_list(&table, "tags");
    if kind == PackKind::Engines {
        if let Some(rt) = table.get("runtime") {
            tags.extend(field_string_list(rt, "tags"));
        }
    }
    let summary = field_str(&table, "summary");
    let covers = field_string_list(&table, "covers");
    let args = field_string_list(&table, "args");
    let limits = field_str(&table, "limits");
    let mut hashed = fs::read(&manifest).with_context(|| format!("reading {}", manifest.display()))?;
    let item_count = match kind {
        PackKind::Voices => {
            let voices = table
                .get("voices")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for voice in &voices {
                tags.extend(field_string_list(voice, "tags"));
            }
            voices.len() as u64
        }
        PackKind::Packs => {
            let (sounds_path, sounds) = read_sounds(dir, &table)?;
            if let Some(path) = sounds_path {
                let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
                hashed.extend(bytes);
            }
            for entry in &sounds {
                tags.extend(field_string_list(entry, "tags"));
            }
            sounds.len() as u64
        }
        PackKind::Adapters | PackKind::Engines => {
            let listed = field_string_list(&table, "functions");
            let count = if listed.is_empty() {
                count_lua_files(&dir.join("functions"))?
            } else {
                listed.len() as u64
            };
            // Script edits in `functions/` must change the manifest hash.
            append_lua_contents(&dir.join("functions"), &mut hashed)?;
            count
        }
        PackKind::Scripts => 0,
    };
    tags.sort();
    tags.dedup();
    Ok(Some(CatalogEntry {
        id: id.to_owned(),
        kind,
        name,
        version,
        language,
        tags,
        summary,
        covers,
        args,
        limits,
        item_count,
        total_bytes: pack_bytes(dir, kind)?,
        manifest_hash: sha256(&hashed).to_string(),
        updated_at: timestamp(dir_modified(dir)),
    }))
}

fn scan_scripts(library_root: &Path) -> Result<Vec<CatalogEntry>> {
    let library = Library::open(library_root);
    let mut latest: BTreeMap<String, Package> = BTreeMap::new();
    for package in library.packages()? {
        let replace = latest.get(&package.name).is_none_or(|existing| {
            version_cmp(&package.version, &existing.version) == Ordering::Greater
        });
        if replace {
            latest.insert(package.name.clone(), package);
        }
    }
    let mut out = Vec::with_capacity(latest.len());
    for package in latest.into_values() {
        let meta = package.dir.join("manifest.lua");
        let (summary, covers, args, limits) = if meta.is_file() {
            let table = read_lua_table(&meta)?;
            (
                field_str(&table, "summary"),
                field_string_list(&table, "covers"),
                field_string_list(&table, "args"),
                field_str(&table, "limits"),
            )
        } else {
            (None, Vec::new(), Vec::new(), None)
        };
        out.push(CatalogEntry {
            id: package.name.clone(),
            kind: PackKind::Scripts,
            name: package.name.clone(),
            version: package.version.clone(),
            language: None,
            tags: package.tags.clone(),
            summary,
            covers,
            args,
            limits,
            item_count: package.scripts.len() as u64,
            total_bytes: pack_bytes(&package.dir, PackKind::Scripts)?,
            manifest_hash: package.hash.to_string(),
            updated_at: timestamp(dir_modified(&package.dir)),
        });
    }
    Ok(out)
}

fn read_sounds(dir: &Path, manifest: &Value) -> Result<(Option<PathBuf>, Vec<Value>)> {
    let assets = field_str(manifest, "assets").unwrap_or_else(|| "assets/".to_owned());
    if !crate::sounds::relative_path(&assets) {
        bail!(
            "{}: assets path {assets:?} escapes the pack",
            dir.display()
        );
    }
    let path = dir.join(&assets).join("sounds.lua");
    if !path.is_file() {
        return Ok((None, Vec::new()));
    }
    let value = read_lua_table(&path)?;
    let entries = value.as_array().cloned().unwrap_or_default();
    Ok((Some(path), entries))
}

fn read_lua_table(path: &Path) -> Result<Value> {
    let at = path.display().to_string();
    let source = fs::read_to_string(path).with_context(|| format!("reading {at}"))?;
    let vm = Vm::new(Limits::default()).map_err(|error| anyhow!("{at}: {error}"))?;
    host::globals(&vm).map_err(|error| anyhow!("{at}: {error}"))?;
    let chunk = vm.load(&at, &source).map_err(|error| anyhow!("{error}"))?;
    let value = vm
        .call(&chunk, vec![])
        .map_err(|error| anyhow!("{at}: {error}"))?
        .ok_or_else(|| anyhow!("{at}: the manifest returns a table"))?;
    vm.from_lua(&value).map_err(|error| anyhow!("{at}: {error}"))
}

fn subdirs(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("listing {}", dir.display())),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("listing {}", dir.display()))?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            dirs.push((name, entry.path()));
        }
    }
    dirs.sort_by_key(|dir| dir.0.clone());
    Ok(dirs)
}

/// Sum of the files `stage_store` would publish for this pack.
fn pack_bytes(dir: &Path, kind: PackKind) -> Result<u64> {
    let mut total = 0u64;
    for rel in bundle::collect_pack_files(dir, kind)? {
        let mut path = dir.to_path_buf();
        for part in rel.split('/') {
            path.push(part);
        }
        total += fs::metadata(&path)
            .with_context(|| format!("reading {}", path.display()))?
            .len();
    }
    Ok(total)
}

fn count_lua_files(dir: &Path) -> Result<u64> {
    let mut files = Vec::new();
    collect_lua_files(dir, &mut files)?;
    Ok(files.len() as u64)
}

fn collect_lua_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).with_context(|| format!("listing {}", dir.display()))? {
        let entry = entry.with_context(|| format!("listing {}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_lua_files(&entry.path(), out)?;
        } else if file_type.is_file() && name.ends_with(".lua") {
            out.push(entry.path());
        }
    }
    Ok(())
}

fn append_lua_contents(dir: &Path, out: &mut Vec<u8>) -> Result<()> {
    let mut files = Vec::new();
    collect_lua_files(dir, &mut files)?;
    files.sort();
    for path in files {
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        out.extend(&bytes);
    }
    Ok(())
}

fn dir_modified(dir: &Path) -> SystemTime {
    fs::metadata(dir)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(UNIX_EPOCH)
}

fn field_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn field_string_list(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn first_runtime_language(table: &Value) -> Option<String> {
    table
        .get("runtime")?
        .get("languages")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|language| !language.is_empty())
        .map(str::to_owned)
}

fn version_cmp(a: &str, b: &str) -> Ordering {
    let mut left = a
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty());
    let mut right = b
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty());
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(n), Ok(m)) => n.cmp(&m),
                    _ => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

fn timestamp(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("a cache path has a parent")?;
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    let mut file = NamedTempFile::new_in(parent)
        .with_context(|| format!("writing {}", path.display()))?;
    file.write_all(bytes)?;
    file.persist(path)
        .map_err(|error| anyhow!("{}: {}", path.display(), error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests;
