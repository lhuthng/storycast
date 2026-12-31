//! Local book importer: EPUB, TXT, Markdown, and chapter/volume folders.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::book::{Book, ChapterKind, Node, NodeId, NodeKind};
use crate::contracts::CrawlResult;
use crate::ids::{ChapterId, Unit};
use crate::steps::StepId;
use crate::workspace::Workspace;

mod epub;
mod text;

#[cfg(test)]
mod tests;

/// How local files map into chapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Granularity {
    /// Follow EPUB TOC/spine, folder layout, or headings automatically.
    #[default]
    Auto,
    /// Treat each file or EPUB as one chapter (for short volumes/essays).
    File,
    /// Force splitting inside files on Markdown or chapter headings.
    Headings,
}

/// Options controlling local book import.
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    pub granularity: Granularity,
    /// Keep cover/copyright/short frontmatter items instead of filtering them.
    pub include_all: bool,
    /// Append this import under a named Volume node.
    pub volume: Option<String>,
    /// Override detected book language (falls back to workspace target language).
    pub language: Option<String>,
    /// Override book title.
    pub title: Option<String>,
    /// Optional heading prefix/substring override for single-file text splitting.
    pub split_marker: Option<String>,
}

/// One extracted chapter ready to seed as a `CrawlResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedChapter {
    pub id: ChapterId,
    pub source_uri: String,
    pub title: String,
    pub text: String,
    pub language: String,
    pub words: usize,
    pub kind: Option<ChapterKind>,
}

/// Parsed book ready for dry-run inspection or seeding into a workspace.
#[derive(Debug, Clone)]
pub struct ImportedBook {
    pub book: Book,
    pub chapters: Vec<ImportedChapter>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

/// Summary returned after writing an import into a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    pub title: String,
    pub chapters_total: usize,
    pub chapters_written: usize,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

/// Reads a local EPUB, TXT, Markdown file, or folder into an `ImportedBook`.
pub fn read_local(path: &Path, options: &ImportOptions, default_lang: &str) -> Result<ImportedBook> {
    if !path.exists() {
        bail!("import path does not exist: {}", path.display());
    }
    let lang = options
        .language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_lang)
        .to_owned();

    let mut imported = if path.is_dir() {
        read_directory(path, options, &lang)?
    } else {
        match ext_lower(path).as_deref() {
            Some("epub") => epub::read_epub(path, options, &lang)?,
            Some("txt" | "md" | "markdown") => text::read_text_file(path, options, &lang)?,
            Some(other) => bail!("unsupported local book format '.{other}' (expected epub, txt, md, or a folder)"),
            None => text::read_text_file(path, options, &lang)?,
        }
    };

    if let Some(title) = options.title.as_deref().filter(|s| !s.trim().is_empty()) {
        imported.book.title = title.trim().to_owned();
    }

    if let Some(vol_name) = options.volume.as_deref().filter(|s| !s.trim().is_empty()) {
        let children = std::mem::take(&mut imported.book.tree);
        imported.book.tree = vec![Node {
            id: NodeId::Volume { n: 1 },
            kind: NodeKind::Volume,
            ordinal: 1,
            title: vol_name.trim().to_owned(),
            url: None,
            chapter: None,
            children,
        }];
    }

    add_sanity_warnings(&mut imported);
    Ok(imported)
}

/// Seeds a local book into `ws` as `Book` (`crawl.discover`) + `CrawlResult` (`crawl.extract`).
pub fn import_into_workspace(
    ws: &mut Workspace,
    path: &Path,
    options: &ImportOptions,
) -> Result<ImportSummary> {
    let default_lang = ws
        .settings()
        .get("language.target")
        .and_then(|v| v.as_str())
        .unwrap_or("en-US")
        .to_owned();

    let imported = read_local(path, options, &default_lang)?;
    if imported.chapters.is_empty() {
        bail!("no chapters found in {}", path.display());
    }

    let previous = ws
        .ledger()
        .held("Book", &Unit::Book)
        .map(|rec| ws.store().get_json::<Book>(&rec.hash))
        .transpose()?;

    let merged = merge_books(previous.as_ref(), imported.book);
    ws.seed(StepId::CrawlDiscover, &Unit::Book, &merged)?;

    let mut written = 0usize;
    for ch in &imported.chapters {
        let result = CrawlResult {
            chapter: ch.id,
            url: ch.source_uri.clone(),
            title: ch.title.clone(),
            text: ch.text.clone(),
            language: ch.language.clone(),
        };
        let unit = Unit::Chapter { id: ch.id };
        let before = ws.ledger().latest("CrawlResult", &unit, Some(StepId::CrawlExtract)).map(|r| r.hash);
        let rec = ws.seed(StepId::CrawlExtract, &unit, &result)?;
        if before != Some(rec.hash) {
            written += 1;
        }
    }

    Ok(ImportSummary {
        title: merged.title,
        chapters_total: imported.chapters.len(),
        chapters_written: written,
        skipped: imported.skipped,
        warnings: imported.warnings,
    })
}

fn read_directory(dir: &Path, options: &ImportOptions, lang: &str) -> Result<ImportedBook> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading directory {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| !n.starts_with('.'))
        })
        .collect();
    entries.sort_by(|a, b| natural_cmp(&path_name(a), &path_name(b)));

    let subdirs: Vec<PathBuf> = entries.iter().filter(|p| p.is_dir()).cloned().collect();
    let epubs: Vec<PathBuf> = entries
        .iter()
        .filter(|p| p.is_file() && ext_lower(p).as_deref() == Some("epub"))
        .cloned()
        .collect();
    let text_files: Vec<PathBuf> = entries
        .iter()
        .filter(|p| {
            p.is_file() && matches!(ext_lower(p).as_deref(), Some("txt" | "md" | "markdown"))
        })
        .cloned()
        .collect();

    let book_title = clean_stem(dir);
    let source = format!("local://dir/{book_title}");
    let mut tree = Vec::new();
    let mut chapters = Vec::new();
    let mut skipped = Vec::new();
    let mut warnings = Vec::new();

    if !epubs.is_empty() {
        for (idx, epub_path) in epubs.iter().enumerate() {
            let vol_n = (idx + 1) as u32;
            let part = epub::read_epub(epub_path, options, lang)?;
            skipped.extend(part.skipped);
            warnings.extend(part.warnings);
            if options.granularity == Granularity::File && part.chapters.len() == 1 {
                tree.extend(part.book.tree);
            } else {
                tree.push(Node {
                    id: NodeId::Volume { n: vol_n },
                    kind: NodeKind::Volume,
                    ordinal: vol_n,
                    title: part.book.title,
                    url: None,
                    chapter: None,
                    children: part.book.tree,
                });
            }
            chapters.extend(part.chapters);
        }
    } else if !subdirs.is_empty() && text_files.is_empty() {
        for (idx, sub) in subdirs.iter().enumerate() {
            let vol_n = (idx + 1) as u32;
            let part = read_flat_text_dir(sub, options, lang, &format!("{}/", path_name(sub)))?;
            skipped.extend(part.skipped);
            warnings.extend(part.warnings);
            if part.chapters.is_empty() {
                continue;
            }
            tree.push(Node {
                id: NodeId::Volume { n: vol_n },
                kind: NodeKind::Volume,
                ordinal: vol_n,
                title: clean_stem(sub),
                url: None,
                chapter: None,
                children: part.book.tree,
            });
            chapters.extend(part.chapters);
        }
    } else if !text_files.is_empty() {
        return read_flat_text_dir(dir, options, lang, "");
    } else {
        bail!("no epub, txt, or markdown files found in {}", dir.display());
    }

    renumber_ordinals(&mut tree);
    Ok(ImportedBook {
        book: Book {
            title: book_title,
            source,
            tree,
        },
        chapters,
        skipped,
        warnings,
    })
}

fn read_flat_text_dir(
    dir: &Path,
    options: &ImportOptions,
    lang: &str,
    uri_prefix: &str,
) -> Result<ImportedBook> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading directory {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('.'))
                && matches!(ext_lower(p).as_deref(), Some("txt" | "md" | "markdown"))
        })
        .collect();
    files.sort_by(|a, b| natural_cmp(&path_name(a), &path_name(b)));

    let mut tree = Vec::new();
    let mut chapters = Vec::new();
    let mut skipped = Vec::new();
    let mut warnings = Vec::new();
    let mut ordinal = 0u32;

    for file in files {
        let file_opts = ImportOptions {
            granularity: if options.granularity == Granularity::Headings {
                Granularity::Headings
            } else {
                Granularity::File
            },
            ..options.clone()
        };
        let part = text::read_text_file_with_prefix(&file, &file_opts, lang, uri_prefix)?;
        skipped.extend(part.skipped);
        warnings.extend(part.warnings);
        for ch in part.chapters {
            ordinal += 1;
            tree.push(Node {
                id: NodeId::Chapter { id: ch.id },
                kind: NodeKind::Chapter,
                ordinal,
                title: ch.title.clone(),
                url: Some(ch.source_uri.clone()),
                chapter: ch.kind,
                children: Vec::new(),
            });
            chapters.push(ch);
        }
    }

    let title = clean_stem(dir);
    Ok(ImportedBook {
        book: Book {
            title: title.clone(),
            source: format!("local://dir/{title}"),
            tree,
        },
        chapters,
        skipped,
        warnings,
    })
}

/// Merges a new local import into an existing `Book`, preserving volume grouping
/// when appending new volumes while keeping previously imported chapters in place.
fn merge_books(previous: Option<&Book>, incoming: Book) -> Book {
    let Some(previous) = previous else {
        return incoming;
    };
    let mut existing: BTreeSet<ChapterId> = previous.chapters().into_iter().collect();
    let has_new_volumes = incoming.tree.iter().any(|n| n.kind == NodeKind::Volume);
    if !has_new_volumes {
        return Book::reconcile(Some(previous), incoming);
    }

    let mut tree = previous.tree.clone();
    let mut next_vol = max_volume_number(&tree) + 1;
    for mut node in incoming.tree {
        if node.kind == NodeKind::Volume {
            node.children.retain(|c| match c.id {
                NodeId::Chapter { id } => existing.insert(id),
                _ => true,
            });
            if !node.children.is_empty() {
                node.id = NodeId::Volume { n: next_vol };
                node.ordinal = next_vol;
                next_vol += 1;
                tree.push(node);
            }
        } else if let NodeId::Chapter { id } = node.id {
            if existing.insert(id) {
                tree.push(node);
            }
        }
    }
    renumber_ordinals(&mut tree);
    Book {
        title: if previous.title.is_empty() {
            incoming.title
        } else {
            previous.title.clone()
        },
        source: incoming.source,
        tree,
    }
}

fn max_volume_number(nodes: &[Node]) -> u32 {
    nodes
        .iter()
        .filter_map(|n| match n.id {
            NodeId::Volume { n } => Some(n),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

pub(crate) fn renumber_ordinals(nodes: &mut [Node]) {
    for (idx, node) in nodes.iter_mut().enumerate() {
        node.ordinal = (idx + 1) as u32;
        if !node.children.is_empty() {
            renumber_ordinals(&mut node.children);
        }
    }
}

pub(crate) fn detect_chapter_kind(title: &str) -> Option<ChapterKind> {
    let lower = title.trim().to_ascii_lowercase();
    if lower.starts_with("prologue") || lower.starts_with("mở đầu") || lower.starts_with("lời mở đầu")
    {
        Some(ChapterKind::Prologue)
    } else if lower.starts_with("interlude") || lower.starts_with("ngoại truyện") {
        Some(ChapterKind::Interlude)
    } else if lower.starts_with("extra")
        || lower.starts_with("epilogue")
        || lower.starts_with("afterword")
        || lower.starts_with("bonus")
    {
        Some(ChapterKind::Extra)
    } else {
        None
    }
}

pub(crate) fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

pub(crate) fn ext_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
}

pub(crate) fn path_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn clean_stem(path: &Path) -> String {
    let raw = path
        .file_stem()
        .or_else(|| path.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    raw.replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Natural filename comparison so `ch2.txt` sorts before `ch10.txt`.
pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();
    loop {
        match (ia.peek(), ib.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let na = take_num(&mut ia);
                let nb = take_num(&mut ib);
                if na != nb {
                    return na.cmp(&nb);
                }
            }
            (Some(ca), Some(cb)) => {
                let la = ca.to_ascii_lowercase();
                let lb = cb.to_ascii_lowercase();
                if la != lb {
                    return la.cmp(&lb);
                }
                ia.next();
                ib.next();
            }
        }
    }
}

fn take_num(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> u64 {
    let mut val = 0u64;
    while let Some(&c) = it.peek() {
        if let Some(d) = c.to_digit(10) {
            val = val.saturating_mul(10).saturating_add(u64::from(d));
            it.next();
        } else {
            break;
        }
    }
    val
}

fn add_sanity_warnings(imported: &mut ImportedBook) {
    for ch in &imported.chapters {
        if ch.words < 50 {
            imported.warnings.push(format!(
                "short chapter '{}' ({} words) — might be a title or frontmatter page",
                ch.title, ch.words
            ));
        } else if ch.words > 15_000 {
            imported.warnings.push(format!(
                "very long chapter '{}' ({} words) — consider --granularity headings or --split-marker",
                ch.title, ch.words
            ));
        }
    }
}
