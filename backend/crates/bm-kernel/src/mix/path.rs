use super::*;

const DEFAULT_TEMPLATE: &str = "{book}/{volume}/{ordinal} - {title}";

struct Place {
    book: String,
    volume: Vec<String>,
    ordinal: u32,
    title: String,
}

fn chapter_place(ws: &Workspace, chapter: ChapterId) -> Result<Place, String> {
    let book: Book = ws.tree().map_err(|e| format!("{e:#}"))?;
    fn walk(
        nodes: &[Node],
        chapter: ChapterId,
        ancestors: &mut Vec<String>,
        seen: &mut u32,
    ) -> Option<(u32, u32, String, Vec<String>)> {
        for node in nodes {
            if node.kind == NodeKind::Chapter {
                *seen += 1;
            }
            if node.id == (NodeId::Chapter { id: chapter }) {
                return Some((node.ordinal, *seen, node.title.clone(), ancestors.clone()));
            }
            let push = matches!(node.kind, NodeKind::Volume | NodeKind::Section);
            if push {
                ancestors.push(node.title.clone());
            }
            if let Some(found) = walk(&node.children, chapter, ancestors, seen) {
                return Some(found);
            }
            if push {
                ancestors.pop();
            }
        }
        None
    }
    let (ordinal, place, title, ancestors) = walk(&book.tree, chapter, &mut Vec::new(), &mut 0)
        .ok_or_else(|| format!("chapter {chapter} is not in the book"))?;
    let book_title = clean_value(&book.title);
    let book_title = if book_title.is_empty() {
        ws.name().to_owned()
    } else {
        book_title
    };
    let volume = ancestors
        .iter()
        .map(|title| clean_value(title))
        .filter(|title| !title.is_empty())
        .collect();
    let ordinal = if ordinal > 0 { ordinal } else { place };
    let title = clean_value(&title);
    let title = if title.is_empty() {
        format!("Chapter {ordinal}")
    } else {
        title
    };
    Ok(Place {
        book: book_title,
        volume,
        ordinal,
        title,
    })
}

/// A template value as a path segment: no separators or illegal characters,
/// squeezed whitespace, no trailing spaces or dots.
fn clean_value(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c == '/' || c == '\\' || c.is_control() {
            out.push('-');
        } else if matches!(c, '?' | ':' | '"' | '*' | '<' | '>' | '|') {
            continue;
        } else {
            out.push(c);
        }
    }
    let squeezed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    squeezed.trim_end_matches([' ', '.']).to_owned()
}

/// The chapter's file path relative to the workspace's `output/` folder.
pub(crate) fn output_rel_path(ws: &Workspace, chapter: ChapterId) -> Result<String, String> {
    let place = chapter_place(ws, chapter)?;
    let template = ws
        .settings()
        .get("book.output_template")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_TEMPLATE);
    let rendered = template
        .replace("{book}", &place.book)
        .replace("{volume}", &place.volume.join(" - "))
        .replace("{ordinal}", &place.ordinal.to_string())
        .replace("{title}", &place.title);
    if rendered.split('/').any(|part| part == "..") {
        return Err("the output template climbs out of output/".to_owned());
    }
    let parts: Vec<&str> = rendered
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        return Err("the output template names no file".to_owned());
    }
    let ext = bm_protocol::MixOutputConfig::from_settings_value(ws.settings().get("mix.output"))
        .map_err(|e| format!("bad mix.output settings: {e:#}"))?
        .format
        .ext();
    let suffix = format!(".{ext}");
    let mut rel = parts.join("/");
    if !rel.to_ascii_lowercase().ends_with(&suffix) {
        rel.push_str(&suffix);
    }
    Ok(rel)
}

pub(crate) fn output_path(ws: &Workspace, chapter: ChapterId) -> Result<PathBuf> {
    let rel = output_rel_path(ws, chapter).map_err(anyhow::Error::msg)?;
    Ok(ws.dir().join("output").join(rel))
}

/// Writes the chapter's finished file under `output/`, atomically.
pub(crate) fn write_output(ws: &Workspace, chapter: ChapterId, bytes: &[u8]) -> Result<PathBuf> {
    let path = super::output_path(ws, chapter)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("chapter.mp3");
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, &path).with_context(|| format!("placing {}", path.display()))?;
    Ok(path)
}
