//! Pure-Rust EPUB 2 & 3 reader (`zip` + `quick-xml` + `scraper`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{bail, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use scraper::{Html, Selector};
use zip::ZipArchive;

use super::{
    clean_stem, detect_chapter_kind, renumber_ordinals, word_count, Granularity, ImportOptions,
    ImportedBook, ImportedChapter,
};
use crate::book::{Book, Node, NodeId, NodeKind};
use crate::ids::ChapterId;

struct OpfData {
    title: String,
    language: Option<String>,
    manifest: BTreeMap<String, ManifestItem>,
    spine: Vec<String>,
    ncx_id: Option<String>,
    nav_href: Option<String>,
}

struct ManifestItem {
    href: String,
    media_type: String,
}

#[derive(Debug, Clone)]
struct TocEntry {
    title: String,
    href: Option<String>,
    children: Vec<TocEntry>,
}

pub(super) fn read_epub(path: &Path, options: &ImportOptions, default_lang: &str) -> Result<ImportedBook> {
    let file = File::open(path).with_context(|| format!("opening epub {}", path.display()))?;
    let mut zip = ZipArchive::new(file).with_context(|| format!("reading epub zip {}", path.display()))?;

    let container_xml = read_zip_text(&mut zip, "META-INF/container.xml")
        .context("reading META-INF/container.xml")?;
    let opf_path = parse_container_opf_path(&container_xml)?;
    let opf_dir = parent_dir(&opf_path);
    let opf_xml = read_zip_text(&mut zip, &opf_path)
        .with_context(|| format!("reading OPF package {opf_path}"))?;
    let opf = parse_opf(&opf_xml)?;

    let lang = options
        .language
        .clone()
        .or(opf.language.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_lang.to_owned());

    let book_title = if !opf.title.trim().is_empty() {
        opf.title.clone()
    } else {
        clean_stem(path)
    };
    let book_slug = clean_stem(path);

    // Parse TOC titles/structure from EPUB 3 nav or EPUB 2 NCX.
    let toc = load_toc(&mut zip, &opf, &opf_dir);
    let mut toc_titles: BTreeMap<String, String> = BTreeMap::new();
    collect_toc_titles(&toc, &mut toc_titles);

    let mut chapters = Vec::new();
    let mut chapter_by_href: BTreeMap<String, ImportedChapter> = BTreeMap::new();
    let mut skipped = Vec::new();

    for (idx, idref) in opf.spine.iter().enumerate() {
        let Some(item) = opf.manifest.get(idref) else {
            continue;
        };
        if !item.media_type.contains("html") && !item.media_type.contains("xml") {
            continue;
        }
        let full_href = join_zip_path(&opf_dir, &item.href);
        let norm_href = normalize_href(&full_href);
        let Ok(xhtml) = read_zip_text(&mut zip, &full_href) else {
            continue;
        };
        let (doc_heading, body) = extract_xhtml_text(&xhtml);
        let title = toc_titles
            .get(&norm_href)
            .cloned()
            .or(doc_heading)
            .unwrap_or_else(|| format!("Chapter {}", idx + 1));
        let words = word_count(&body);

        if !options.include_all && should_skip_frontmatter(&title, &norm_href, words) {
            skipped.push(format!("{title} ({words} words)"));
            continue;
        }
        if body.trim().is_empty() {
            skipped.push(format!("{title} (empty)"));
            continue;
        }

        let source_uri = format!("local://epub/{book_slug}/{norm_href}");
        let ch = ImportedChapter {
            id: ChapterId::from_url(&source_uri),
            source_uri,
            title: title.clone(),
            text: body,
            language: lang.clone(),
            words,
            kind: detect_chapter_kind(&title),
        };
        chapter_by_href.insert(norm_href, ch.clone());
        chapters.push(ch);
    }

    // `--granularity file`: merge the whole short EPUB into a single chapter.
    if options.granularity == Granularity::File && !chapters.is_empty() {
        let merged_text = chapters
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let source_uri = format!("local://epub/{book_slug}");
        let id = ChapterId::from_url(&source_uri);
        let words = word_count(&merged_text);
        let single = ImportedChapter {
            id,
            source_uri: source_uri.clone(),
            title: book_title.clone(),
            text: merged_text,
            language: lang,
            words,
            kind: None,
        };
        let tree = vec![Node {
            id: NodeId::Chapter { id },
            kind: NodeKind::Chapter,
            ordinal: 1,
            title: book_title.clone(),
            url: Some(source_uri),
            chapter: None,
            children: Vec::new(),
        }];
        return Ok(ImportedBook {
            book: Book {
                title: book_title,
                source: format!("local://epub/{book_slug}"),
                tree,
            },
            chapters: vec![single],
            skipped,
            warnings: Vec::new(),
        });
    }

    // Detect page-per-file (PDF/OCR-converted) EPUBs with no TOC and stitch pages into chapters.
    let mut warnings = Vec::new();
    if toc.is_empty()
        && options.granularity != Granularity::File
        && is_page_per_file(&chapters)
    {
        let stitched = stitch_page_epub(
            &chapters,
            &book_slug,
            &lang,
            options.split_marker.as_deref(),
        );
        if !stitched.is_empty() {
            warnings.push(format!(
                "detected page-per-file EPUB with empty TOC ({} pages) — stitched into {} chapters",
                chapters.len(),
                stitched.len()
            ));
            chapters = stitched;
        }
    }

    let mut tree = build_tree_from_toc(&toc, &chapter_by_href, &chapters);
    if tree.is_empty() {
        tree = chapters
            .iter()
            .enumerate()
            .map(|(i, ch)| Node {
                id: NodeId::Chapter { id: ch.id },
                kind: NodeKind::Chapter,
                ordinal: (i + 1) as u32,
                title: ch.title.clone(),
                url: Some(ch.source_uri.clone()),
                chapter: ch.kind,
                children: Vec::new(),
            })
            .collect();
    } else {
        renumber_ordinals(&mut tree);
    }

    Ok(ImportedBook {
        book: Book {
            title: book_title,
            source: format!("local://epub/{book_slug}"),
            tree,
        },
        chapters,
        skipped,
        warnings,
    })
}

fn read_zip_text(zip: &mut ZipArchive<File>, name: &str) -> Result<String> {
    let mut entry = zip
        .by_name(name)
        .with_context(|| format!("missing entry {name} in epub"))?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn parse_container_opf_path(xml: &str) -> Result<String> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e) | Event::Start(e)) if local_name(e.name().as_ref()) == b"rootfile" => {
                for attr in e.attributes().flatten() {
                    if local_name(attr.key.as_ref()) == b"full-path" {
                        return Ok(attr.unescape_value()?.into_owned());
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("invalid container.xml: {e}"),
            _ => {}
        }
        buf.clear();
    }
    bail!("container.xml has no rootfile full-path")
}

fn parse_opf(xml: &str) -> Result<OpfData> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut title = String::new();
    let mut language = None;
    let mut manifest = BTreeMap::new();
    let mut spine = Vec::new();
    let mut ncx_id = None;
    let mut nav_href = None;
    let mut in_title = false;
    let mut in_lang = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                b"title" => in_title = true,
                b"language" => in_lang = true,
                b"spine" => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"toc" {
                            ncx_id = Some(attr.unescape_value()?.into_owned());
                        }
                    }
                }
                b"item" => record_manifest_item(&e, &mut manifest, &mut nav_href)?,
                b"itemref" => record_spine_item(&e, &mut spine)?,
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                b"item" => record_manifest_item(&e, &mut manifest, &mut nav_href)?,
                b"itemref" => record_spine_item(&e, &mut spine)?,
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if in_title && title.is_empty() {
                    title = t.unescape()?.trim().to_owned();
                } else if in_lang && language.is_none() {
                    let s = t.unescape()?.trim().to_owned();
                    if !s.is_empty() {
                        language = Some(s);
                    }
                }
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                b"title" => in_title = false,
                b"language" => in_lang = false,
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => bail!("invalid OPF xml: {e}"),
            _ => {}
        }
        buf.clear();
    }

    Ok(OpfData {
        title,
        language,
        manifest,
        spine,
        ncx_id,
        nav_href,
    })
}

fn record_manifest_item(
    e: &quick_xml::events::BytesStart<'_>,
    manifest: &mut BTreeMap<String, ManifestItem>,
    nav_href: &mut Option<String>,
) -> Result<()> {
    let mut id = None;
    let mut href = None;
    let mut media_type = String::new();
    let mut is_nav = false;
    for attr in e.attributes().flatten() {
        match local_name(attr.key.as_ref()) {
            b"id" => id = Some(attr.unescape_value()?.into_owned()),
            b"href" => href = Some(attr.unescape_value()?.into_owned()),
            b"media-type" => media_type = attr.unescape_value()?.into_owned(),
            b"properties" => {
                let props = attr.unescape_value()?;
                if props.split_whitespace().any(|p| p == "nav") {
                    is_nav = true;
                }
            }
            _ => {}
        }
    }
    if let (Some(id), Some(href)) = (id, href) {
        if is_nav {
            *nav_href = Some(href.clone());
        }
        manifest.insert(id, ManifestItem { href, media_type });
    }
    Ok(())
}

fn record_spine_item(e: &quick_xml::events::BytesStart<'_>, spine: &mut Vec<String>) -> Result<()> {
    let mut idref = None;
    let mut linear = true;
    for attr in e.attributes().flatten() {
        match local_name(attr.key.as_ref()) {
            b"idref" => idref = Some(attr.unescape_value()?.into_owned()),
            b"linear" if attr.unescape_value()?.eq_ignore_ascii_case("no") => {
                linear = false;
            }
            _ => {}
        }
    }
    if linear {
        if let Some(idref) = idref {
            spine.push(idref);
        }
    }
    Ok(())
}

fn load_toc(zip: &mut ZipArchive<File>, opf: &OpfData, opf_dir: &str) -> Vec<TocEntry> {
    if let Some(nav_rel) = opf.nav_href.as_deref() {
        let nav_full = join_zip_path(opf_dir, nav_rel);
        let nav_dir = parent_dir(&nav_full);
        if let Ok(xhtml) = read_zip_text(zip, &nav_full) {
            let entries = parse_nav_toc(&xhtml, &nav_dir);
            if !entries.is_empty() {
                return entries;
            }
        }
    }
    if let Some(ncx_id) = opf.ncx_id.as_deref() {
        if let Some(item) = opf.manifest.get(ncx_id) {
            let ncx_full = join_zip_path(opf_dir, &item.href);
            let ncx_dir = parent_dir(&ncx_full);
            if let Ok(xml) = read_zip_text(zip, &ncx_full) {
                return parse_ncx_toc(&xml, &ncx_dir);
            }
        }
    }
    Vec::new()
}

fn parse_nav_toc(xhtml: &str, nav_dir: &str) -> Vec<TocEntry> {
    let doc = Html::parse_document(xhtml);
    let nav_sel = Selector::parse("nav").expect("valid selector");
    let ol_sel = Selector::parse("ol").expect("valid selector");

    let target_nav = doc
        .select(&nav_sel)
        .find(|n| {
            n.value()
                .attrs()
                .any(|(k, v)| (k.ends_with("type") || k == "role") && v.contains("toc"))
        })
        .or_else(|| doc.select(&nav_sel).next());

    let Some(nav) = target_nav else {
        return Vec::new();
    };
    let Some(ol) = nav.select(&ol_sel).next() else {
        return Vec::new();
    };
    parse_nav_list(ol, nav_dir)
}

fn parse_nav_list(ol: scraper::ElementRef<'_>, nav_dir: &str) -> Vec<TocEntry> {
    let mut out = Vec::new();
    for child in ol.children() {
        let Some(li) = scraper::ElementRef::wrap(child) else {
            continue;
        };
        if li.value().name() != "li" {
            continue;
        }
        let mut title = String::new();
        let mut href = None;
        let mut children = Vec::new();
        for sub in li.children() {
            let Some(el) = scraper::ElementRef::wrap(sub) else {
                continue;
            };
            match el.value().name() {
                "a" => {
                    title = collapse_ws(&el.text().collect::<String>());
                    if let Some(h) = el.value().attr("href") {
                        href = Some(normalize_href(&join_zip_path(nav_dir, h)));
                    }
                }
                "span" if title.is_empty() => {
                    title = collapse_ws(&el.text().collect::<String>());
                }
                "ol" => {
                    children = parse_nav_list(el, nav_dir);
                }
                _ => {}
            }
        }
        if !title.is_empty() || !children.is_empty() {
            out.push(TocEntry {
                title,
                href,
                children,
            });
        }
    }
    out
}

fn parse_ncx_toc(xml: &str, ncx_dir: &str) -> Vec<TocEntry> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut stack: Vec<TocEntry> = Vec::new();
    let mut roots: Vec<TocEntry> = Vec::new();
    let mut in_text = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                b"navPoint" => stack.push(TocEntry {
                    title: String::new(),
                    href: None,
                    children: Vec::new(),
                }),
                b"text" if !stack.is_empty() => in_text = true,
                b"content" if !stack.is_empty() => {
                    if let Some(src) = attr_val(&e, b"src") {
                        if let Some(top) = stack.last_mut() {
                            top.href = Some(normalize_href(&join_zip_path(ncx_dir, &src)));
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == b"content" && !stack.is_empty() {
                    if let Some(src) = attr_val(&e, b"src") {
                        if let Some(top) = stack.last_mut() {
                            top.href = Some(normalize_href(&join_zip_path(ncx_dir, &src)));
                        }
                    }
                }
            }
            Ok(Event::Text(t)) if in_text => {
                if let Ok(s) = t.unescape() {
                    if let Some(top) = stack.last_mut() {
                        if top.title.is_empty() {
                            top.title = collapse_ws(&s);
                        }
                    }
                }
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                b"text" => in_text = false,
                b"navPoint" => {
                    if let Some(done) = stack.pop() {
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(done);
                        } else {
                            roots.push(done);
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    roots
}

fn collect_toc_titles(entries: &[TocEntry], out: &mut BTreeMap<String, String>) {
    for entry in entries {
        if let Some(href) = &entry.href {
            if !entry.title.is_empty() {
                out.entry(href.clone()).or_insert_with(|| entry.title.clone());
            }
        }
        collect_toc_titles(&entry.children, out);
    }
}

fn build_tree_from_toc(
    toc: &[TocEntry],
    chapters_by_href: &BTreeMap<String, ImportedChapter>,
    ordered: &[ImportedChapter],
) -> Vec<Node> {
    let mut used = std::collections::BTreeSet::new();
    let mut vol_n = 0u32;
    let mut nodes = build_toc_nodes(toc, chapters_by_href, &mut used, &mut vol_n);
    // Append any spine chapters not referenced by TOC in exact spine order.
    for ch in ordered {
        if used.insert(ch.id) {
            nodes.push(Node {
                id: NodeId::Chapter { id: ch.id },
                kind: NodeKind::Chapter,
                ordinal: 0,
                title: ch.title.clone(),
                url: Some(ch.source_uri.clone()),
                chapter: ch.kind,
                children: Vec::new(),
            });
        }
    }
    nodes
}

fn is_page_per_file(chapters: &[ImportedChapter]) -> bool {
    if chapters.len() < 10 {
        return false;
    }
    let page_like = chapters
        .iter()
        .filter(|c| {
            let t = c.title.trim().to_ascii_lowercase();
            t.starts_with("page ") || c.source_uri.to_ascii_lowercase().contains("/page_")
        })
        .count();
    page_like * 2 >= chapters.len()
}

fn stitch_page_epub(
    pages: &[ImportedChapter],
    book_slug: &str,
    lang: &str,
    split_marker: Option<&str>,
) -> Vec<ImportedChapter> {
    let mut out = Vec::new();
    let mut current_title: Option<String> = None;
    let mut current_parts: Vec<String> = Vec::new();

    for page in pages {
        // Drop OCR accuracy notice / low-confidence illustration pages.
        if page.source_uri.to_ascii_lowercase().ends_with("/notice.html")
            || page.text.contains("estimated to be only")
        {
            continue;
        }
        let trimmed = page.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(heading) = detect_page_chapter_start(trimmed, split_marker) {
            flush_stitched(&mut out, &mut current_title, &mut current_parts, book_slug, lang);
            current_title = Some(heading);
            current_parts.push(trimmed.to_owned());
        } else if current_title.is_some() {
            current_parts.push(trimmed.to_owned());
        }
    }
    flush_stitched(&mut out, &mut current_title, &mut current_parts, book_slug, lang);
    out
}

fn flush_stitched(
    out: &mut Vec<ImportedChapter>,
    current_title: &mut Option<String>,
    current_parts: &mut Vec<String>,
    book_slug: &str,
    lang: &str,
) {
    if let Some(title) = current_title.take() {
        let text = current_parts.join("\n\n");
        let words = word_count(&text);
        if words > 0 {
            let idx = out.len() + 1;
            let source_uri = format!("local://epub/{book_slug}/stitched-{idx}");
            let kind = detect_chapter_kind(&title);
            out.push(ImportedChapter {
                id: ChapterId::from_url(&source_uri),
                source_uri,
                title,
                text,
                language: lang.to_owned(),
                words,
                kind,
            });
        }
    }
    current_parts.clear();
}

/// Detects a chapter heading at the start of an OCR/page-per-file EPUB page.
fn detect_page_chapter_start(text: &str, split_marker: Option<&str>) -> Option<String> {
    if let Some(pat) = split_marker.filter(|p| !p.is_empty()) {
        if text.starts_with(pat) {
            return Some(short_heading(text));
        }
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("chapter ") {
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some(short_heading(text));
        }
    }
    if lower.starts_with("chương ") || lower.starts_with("chuong ") {
        return Some(short_heading(text));
    }
    for kw in ["prologue", "epilogue", "interlude", "afterword"] {
        if lower == kw
            || lower
                .strip_prefix(kw)
                .is_some_and(|r| r.starts_with([':', ' ', '\n', '—', '-']))
        {
            return Some(short_heading(text));
        }
    }
    None
}

fn short_heading(text: &str) -> String {
    let first_line = text.lines().next().unwrap_or(text).trim();
    // Stop before opening dialogue quote or sentence boundary if body text ran onto the same line.
    let mut cut = first_line.len();
    for (idx, ch) in first_line.char_indices() {
        if matches!(ch, '“' | '"' | '.' | '!' | '?') || idx >= 64 {
            cut = idx;
            break;
        }
    }
    let candidate = first_line[..cut].trim();
    if candidate.is_empty() {
        first_line.chars().take(48).collect()
    } else {
        candidate.to_owned()
    }
}

fn build_toc_nodes(
    toc: &[TocEntry],
    chapters: &BTreeMap<String, ImportedChapter>,
    used: &mut std::collections::BTreeSet<ChapterId>,
    vol_n: &mut u32,
) -> Vec<Node> {
    let mut out = Vec::new();
    for entry in toc {
        if !entry.children.is_empty() {
            let children = build_toc_nodes(&entry.children, chapters, used, vol_n);
            if !children.is_empty() {
                *vol_n += 1;
                out.push(Node {
                    id: NodeId::Volume { n: *vol_n },
                    kind: NodeKind::Volume,
                    ordinal: *vol_n,
                    title: entry.title.clone(),
                    url: None,
                    chapter: None,
                    children,
                });
            }
        } else if let Some(href) = &entry.href {
            if let Some(ch) = chapters.get(href) {
                if used.insert(ch.id) {
                    out.push(Node {
                        id: NodeId::Chapter { id: ch.id },
                        kind: NodeKind::Chapter,
                        ordinal: 0,
                        title: ch.title.clone(),
                        url: Some(ch.source_uri.clone()),
                        chapter: ch.kind,
                        children: Vec::new(),
                    });
                }
            }
        }
    }
    out
}

fn extract_xhtml_text(xhtml: &str) -> (Option<String>, String) {
    let doc = Html::parse_document(xhtml);
    let heading_sel = Selector::parse("h1, h2, title").expect("valid selector");
    let block_sel = Selector::parse("body p, body blockquote, body li, body h1, body h2, body h3")
        .expect("valid selector");

    let heading = doc
        .select(&heading_sel)
        .map(|el| collapse_ws(&el.text().collect::<String>()))
        .find(|s| !s.is_empty());

    let mut paragraphs = Vec::new();
    for el in doc.select(&block_sel) {
        let text = collapse_ws(&el.text().collect::<String>());
        if !text.is_empty() {
            paragraphs.push(text);
        }
    }
    if paragraphs.is_empty() {
        let body_sel = Selector::parse("body").expect("valid selector");
        if let Some(body) = doc.select(&body_sel).next() {
            let fallback = collapse_ws(&body.text().collect::<String>());
            if !fallback.is_empty() {
                paragraphs.push(fallback);
            }
        }
    }
    (heading, paragraphs.join("\n\n"))
}

fn should_skip_frontmatter(title: &str, href: &str, words: usize) -> bool {
    if words == 0 {
        return true;
    }
    let t = title.to_ascii_lowercase();
    let h = href.to_ascii_lowercase();
    let looks_meta = [
        "cover",
        "copyright",
        "colophon",
        "imprint",
        "title page",
        "titlepage",
        "table of contents",
        "contents",
        "halftitle",
        "dedication",
        "nav.xhtml",
        "toc.xhtml",
    ]
    .iter()
    .any(|kw| t.contains(kw) || h.contains(kw));
    looks_meta && words < 250
}

fn attr_val(e: &quick_xml::events::BytesStart<'_>, name: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| local_name(a.key.as_ref()) == name)
        .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

fn local_name(raw: &[u8]) -> &[u8] {
    raw.rsplit(|&b| b == b':').next().unwrap_or(raw)
}

fn parent_dir(path: &str) -> String {
    match path.rfind('/') {
        Some(idx) => path[..idx].to_owned(),
        None => String::new(),
    }
}

fn join_zip_path(base_dir: &str, rel: &str) -> String {
    let clean_rel = rel.split('#').next().unwrap_or(rel);
    let combined = if base_dir.is_empty() {
        clean_rel.to_owned()
    } else {
        format!("{base_dir}/{clean_rel}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn normalize_href(href: &str) -> String {
    href.split('#').next().unwrap_or(href).trim_start_matches('/').to_owned()
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
