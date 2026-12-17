//! The optional section tree a crawler describes: `data/outline.json`.
//!
//! A flat book has no outline. A sectioned book maps every chapter number to a
//! short `sNN-MM` key; the display titles stay here, never in file names.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outline {
    #[serde(default)]
    pub version: u32,
    /// In reading order. `first` and `last` are dense chapter numbers.
    #[serde(default)]
    pub sections: Vec<Section>,
    /// Dense chapter number -> its short key and display title.
    #[serde(default)]
    pub chapters: BTreeMap<u32, Chapter>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub title: String,
    pub first: u32,
    pub last: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub key: String,
    /// 1-based index into [`Outline::sections`].
    pub section: usize,
    #[serde(default)]
    pub title: String,
    /// The page the chapter was adopted from, for detecting a shifted crawl.
    #[serde(default)]
    pub url: Option<String>,
}

/// A cached parse, keyed by mtime and length so a written outline is seen.
type Cache = HashMap<PathBuf, (SystemTime, u64, Outline)>;
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

impl Outline {
    /// Read the outline beside `work`, or `None` for a flat book.
    pub fn load(layout: &crate::Layout) -> Option<Outline> {
        Self::load_file(&layout.outline())
    }

    pub fn load_file(path: &Path) -> Option<Outline> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let len = meta.len();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(cache) = cache.lock() {
            if let Some((seen, seen_len, doc)) = cache.get(path) {
                if *seen == mtime && *seen_len == len {
                    return Some(doc.clone());
                }
            }
        }
        let doc: Outline = crate::read_json(path).ok()?;
        if doc.chapters.is_empty() {
            return None;
        }
        if let Ok(mut cache) = cache.lock() {
            cache.insert(path.to_path_buf(), (mtime, len, doc.clone()));
        }
        Some(doc)
    }

    /// Build the tree a sectioned index describes. No sections means flat.
    pub fn from_index(index: &crate::crawl::CrawlIndex) -> Result<Option<Outline>> {
        let sectioned = index
            .chapters()
            .values()
            .any(|chapter| !chapter.section.trim().is_empty());
        if !sectioned {
            return Ok(None);
        }

        let mut sections: Vec<Section> = Vec::new();
        let mut chapters: BTreeMap<u32, Chapter> = BTreeMap::new();
        let mut seen: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut local = 0u32;
        for (&n, chapter) in index.chapters() {
            if chapter.absent {
                continue;
            }
            let label = chapter.section.trim();
            if label.is_empty() {
                bail!("chapter {n} has no section while the crawl has sections");
            }
            if label != current {
                if seen.iter().any(|s| s == label) {
                    bail!("section {label:?} appears twice; sections must be consecutive");
                }
                seen.push(label.to_string());
                sections.push(Section {
                    title: label.to_string(),
                    first: n,
                    last: n,
                });
                current = label.to_string();
                local = 0;
            }
            local += 1;
            let section = sections.len();
            if let Some(last) = sections.last_mut() {
                last.last = n;
            }
            chapters.insert(
                n,
                Chapter {
                    key: format!("s{section:02}-{local:02}"),
                    section,
                    title: chapter.title.trim().to_string(),
                    url: chapter.url.clone(),
                },
            );
        }
        if chapters.is_empty() {
            return Ok(None);
        }
        Ok(Some(Outline {
            version: 1,
            sections,
            chapters,
        }))
    }

    /// Write a sectioned crawl's tree, refusing a change that would move an
    /// existing chapter to another key. Appending after the old tail is safe.
    pub fn save_checked(&self, layout: &crate::Layout) -> Result<bool> {
        let path = layout.outline();
        let old = Self::load_file(&path);
        if let Some(old) = &old {
            for (n, was) in &old.chapters {
                let Some(now) = self.chapters.get(n) else {
                    bail!(
                        "the crawl structure lost chapter {n} ({}). Start a fresh \
                         workspace or restore the old section order.",
                        was.key
                    );
                };
                if now.key != was.key {
                    bail!(
                        "the crawl structure changed at chapter {n}: {} became {}. \
                         Start a fresh workspace or restore the old section order; \
                         old task rows must not move to other chapters.",
                        was.key,
                        now.key
                    );
                }
                if let (Some(was_url), Some(now_url)) = (&was.url, &now.url) {
                    if was_url != now_url {
                        bail!(
                            "the crawl structure changed at chapter {n}: the page moved \
                             to {now_url}. Start a fresh workspace or restore the old \
                             section order."
                        );
                    }
                }
            }
        }
        if old.as_ref() == Some(self) {
            return Ok(false);
        }
        let text = serde_json::to_string_pretty(self)?;
        crate::atomic_write(&path, &text)?;
        Ok(true)
    }

    /// A flat index in a workspace that already has an outline means the crawl
    /// changed shape. Keep the old keys rather than silently dropping them.
    pub fn ensure_flat(layout: &crate::Layout) -> Result<()> {
        if let Some(old) = Self::load(layout) {
            bail!(
                "the crawl structure changed: this workspace has a sectioned outline \
                 with {} chapter(s), but the new index is flat. Start a fresh \
                 workspace or restore the sectioned crawl.",
                old.chapters.len()
            );
        }
        Ok(())
    }

    pub fn chapter(&self, n: u32) -> Option<&Chapter> {
        self.chapters.get(&n)
    }

    pub fn chapter_by_key(&self, key: &str) -> Option<(u32, &Chapter)> {
        let want = key.trim().to_ascii_lowercase();
        self.chapters
            .iter()
            .find(|(_, c)| c.key.eq_ignore_ascii_case(&want))
            .map(|(n, c)| (*n, c))
    }

    /// The output prefix (`S02-05`) for a chapter, if it has one.
    pub fn output_prefix(&self, n: u32) -> Option<String> {
        self.chapter(n).map(|c| c.key.to_ascii_uppercase())
    }

    /// Which section a chapter sits in, for the screens.
    pub fn label(&self, n: u32) -> Option<(&str, &str)> {
        let chapter = self.chapter(n)?;
        let section = self.sections.get(chapter.section.checked_sub(1)?)?;
        Some((&section.title, &chapter.title))
    }
}

#[cfg(test)]
mod tests;
