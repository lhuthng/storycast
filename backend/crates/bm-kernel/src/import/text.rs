//! Plain text and Markdown local book importer (`encoding_rs` decoding + heading split).

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use encoding_rs::UTF_8;

use super::{
    clean_stem, detect_chapter_kind, ext_lower, path_name, renumber_ordinals, word_count,
    Granularity, ImportOptions, ImportedBook, ImportedChapter,
};
use crate::book::{Book, Node, NodeId, NodeKind};
use crate::ids::ChapterId;

struct SectionChunk {
    volume: Option<String>,
    title: String,
    body: String,
}

pub(super) fn read_text_file(
    path: &Path,
    options: &ImportOptions,
    lang: &str,
) -> Result<ImportedBook> {
    read_text_file_with_prefix(path, options, lang, "")
}

pub(super) fn read_text_file_with_prefix(
    path: &Path,
    options: &ImportOptions,
    lang: &str,
    uri_prefix: &str,
) -> Result<ImportedBook> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let raw = decode_text(&bytes);
    let is_md = matches!(ext_lower(path).as_deref(), Some("md" | "markdown"));
    let stem = clean_stem(path);
    let fname = path_name(path);

    let chunks = match options.granularity {
        Granularity::File => vec![single_chunk(&stem, &raw, is_md)],
        Granularity::Auto | Granularity::Headings => {
            let split = split_text_chunks(&raw, is_md, options.split_marker.as_deref());
            if split.is_empty() {
                vec![single_chunk(&stem, &raw, is_md)]
            } else {
                split
            }
        }
    };

    let mut chapters = Vec::new();
    let mut tree = Vec::new();
    let mut current_vol: Option<(u32, String, Vec<Node>)> = None;
    let mut vol_counter = 0u32;

    for (idx, chunk) in chunks.into_iter().enumerate() {
        let body = if is_md {
            strip_markdown(&chunk.body)
        } else {
            normalize_plain(&chunk.body)
        };
        if body.is_empty() {
            continue;
        }
        let source_uri = format!("local://text/{uri_prefix}{fname}#{}", idx + 1);
        let id = ChapterId::from_url(&source_uri);
        let words = word_count(&body);
        let kind = detect_chapter_kind(&chunk.title);
        let node = Node {
            id: NodeId::Chapter { id },
            kind: NodeKind::Chapter,
            ordinal: 0,
            title: chunk.title.clone(),
            url: Some(source_uri.clone()),
            chapter: kind,
            children: Vec::new(),
        };
        chapters.push(ImportedChapter {
            id,
            source_uri,
            title: chunk.title,
            text: body,
            language: lang.to_owned(),
            words,
            kind,
        });

        match chunk.volume {
            Some(vol_title) => {
                let same = current_vol
                    .as_ref()
                    .is_some_and(|(_, title, _)| title == &vol_title);
                if !same {
                    if let Some((n, title, children)) = current_vol.take() {
                        tree.push(Node {
                            id: NodeId::Volume { n },
                            kind: NodeKind::Volume,
                            ordinal: n,
                            title,
                            url: None,
                            chapter: None,
                            children,
                        });
                    }
                    vol_counter += 1;
                    current_vol = Some((vol_counter, vol_title, Vec::new()));
                }
                if let Some((_, _, ref mut children)) = current_vol {
                    children.push(node);
                }
            }
            None => {
                if let Some((n, title, children)) = current_vol.take() {
                    tree.push(Node {
                        id: NodeId::Volume { n },
                        kind: NodeKind::Volume,
                        ordinal: n,
                        title,
                        url: None,
                        chapter: None,
                        children,
                    });
                }
                tree.push(node);
            }
        }
    }

    if let Some((n, title, children)) = current_vol.take() {
        tree.push(Node {
            id: NodeId::Volume { n },
            kind: NodeKind::Volume,
            ordinal: n,
            title,
            url: None,
            chapter: None,
            children,
        });
    }

    renumber_ordinals(&mut tree);
    Ok(ImportedBook {
        book: Book {
            title: stem.clone(),
            source: format!("local://text/{uri_prefix}{fname}"),
            tree,
        },
        chapters,
        skipped: Vec::new(),
        warnings: Vec::new(),
    })
}

fn single_chunk(stem: &str, raw: &str, is_md: bool) -> SectionChunk {
    let mut lines = raw.lines();
    let first = lines.next().map(str::trim).unwrap_or("");
    if is_md {
        if let Some(h) = first.strip_prefix("# ") {
            let rest: Vec<&str> = lines.collect();
            return SectionChunk {
                volume: None,
                title: h.trim().to_owned(),
                body: rest.join("\n"),
            };
        }
    }
    SectionChunk {
        volume: None,
        title: stem.to_owned(),
        body: raw.to_owned(),
    }
}

fn split_text_chunks(raw: &str, is_md: bool, marker: Option<&str>) -> Vec<SectionChunk> {
    let lines: Vec<&str> = raw.lines().collect();
    let has_h1 = is_md && lines.iter().any(|l| l.trim_start().starts_with("# "));
    let has_h2 = is_md && lines.iter().any(|l| l.trim_start().starts_with("## "));
    let nested_md = has_h1 && has_h2 && marker.is_none();

    let mut chunks = Vec::new();
    let mut active_vol: Option<String> = None;
    let mut current_title: Option<String> = None;
    let mut current_lines: Vec<&str> = Vec::new();

    for line in &lines {
        let trimmed = line.trim();
        if let Some(pat) = marker {
            if !pat.is_empty() && trimmed.starts_with(pat) {
                flush_chunk(&mut chunks, &active_vol, &mut current_title, &mut current_lines);
                current_title = Some(trimmed.to_owned());
                continue;
            }
        } else if nested_md {
            if let Some(h1) = trimmed.strip_prefix("# ") {
                flush_chunk(&mut chunks, &active_vol, &mut current_title, &mut current_lines);
                active_vol = Some(h1.trim().to_owned());
                continue;
            }
            if let Some(h2) = trimmed.strip_prefix("## ") {
                flush_chunk(&mut chunks, &active_vol, &mut current_title, &mut current_lines);
                current_title = Some(h2.trim().to_owned());
                continue;
            }
        } else if is_md {
            if let Some(h) = trimmed.strip_prefix("# ").or_else(|| trimmed.strip_prefix("## ")) {
                flush_chunk(&mut chunks, &active_vol, &mut current_title, &mut current_lines);
                current_title = Some(h.trim().to_owned());
                continue;
            }
        } else if is_plain_chapter_heading(trimmed) {
            flush_chunk(&mut chunks, &active_vol, &mut current_title, &mut current_lines);
            current_title = Some(trimmed.to_owned());
            continue;
        }
        current_lines.push(line);
    }
    flush_chunk(&mut chunks, &active_vol, &mut current_title, &mut current_lines);
    chunks
}

fn flush_chunk(
    chunks: &mut Vec<SectionChunk>,
    active_vol: &Option<String>,
    current_title: &mut Option<String>,
    current_lines: &mut Vec<&str>,
) {
    if let Some(title) = current_title.take() {
        let body = current_lines.join("\n").trim().to_owned();
        if !body.is_empty() {
            chunks.push(SectionChunk {
                volume: active_vol.clone(),
                title,
                body,
            });
        }
    }
    current_lines.clear();
}

fn is_plain_chapter_heading(line: &str) -> bool {
    if line.is_empty() || line.len() > 100 {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    let prefixes = [
        "chapter ",
        "chương ",
        "chuong ",
        "prologue",
        "epilogue",
        "interlude",
        "part ",
        "book ",
        "hồi ",
    ];
    prefixes.iter().any(|p| lower.starts_with(p))
}

fn decode_text(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.trim_start_matches('\u{feff}').to_owned();
    }
    let (decoded, _, _) = UTF_8.decode(bytes);
    decoded.trim_start_matches('\u{feff}').to_owned()
}

fn normalize_plain(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_owned()
}

/// Strips inline Markdown formatting so TTS never speaks `**`, `#`, or URLs.
fn strip_markdown(text: &str) -> String {
    let mut out = Vec::new();
    for raw_line in text.replace("\r\n", "\n").lines() {
        let trimmed = raw_line.trim();
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            continue;
        }
        // Drop standalone Markdown image embeds.
        if trimmed.starts_with("![") && trimmed.ends_with(')') {
            continue;
        }
        let line = trimmed
            .trim_start_matches('#')
            .trim_start_matches('>')
            .trim_start();
        let line = strip_md_links(line);
        let line = line
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        out.push(line);
    }
    out.join("\n").trim().to_owned()
}

fn strip_md_links(line: &str) -> String {
    let mut res = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(close_br) = chars[i + 1..].iter().position(|&c| c == ']') {
                let close_br = i + 1 + close_br;
                if close_br + 1 < chars.len() && chars[close_br + 1] == '(' {
                    if let Some(close_p) = chars[close_br + 2..].iter().position(|&c| c == ')') {
                        for &c in &chars[i + 1..close_br] {
                            res.push(c);
                        }
                        i = close_br + 2 + close_p + 1;
                        continue;
                    }
                }
            }
        }
        res.push(chars[i]);
        i += 1;
    }
    res
}
