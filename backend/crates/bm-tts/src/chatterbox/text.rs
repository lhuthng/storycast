//! Text cleaning, expression tag validation, and sentence/clause chunking for Chatterbox.

use super::*;

/// Keep each request below the tokenizer limit and the ~25-30 s range where
/// Turbo decoding can drift; longer input is split at sentence or clause
/// boundaries.
pub(super) const MAX_CHUNK_WORDS: usize = 25;
const CHUNK_TAIL_SLACK: usize = 3;
pub(super) const CLAUSE_PAUSE_SECS: f64 = 0.12;

/// Decorative marks used to underline or hide letters (censor marks, zero-width
/// joiners) that the tokenizer would read as stray characters or stall on.
fn is_decorative_mark(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{200B}'..='\u{200D}'
            | '\u{2060}'
            | '\u{FEFF}'
            | '\u{0305}'
            | '\u{0332}'..='\u{0338}'
    )
}

/// Prepare text for the GPT-2 byte-level tokenizer.
pub(super) fn clean_text(text: &str) -> String {
    let stripped: String = text.chars().filter(|c| !is_decorative_mark(*c)).collect();
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return "You need to add some text for me to talk.".into();
    }
    let mut out = trimmed.to_string();
    while out.contains("……") {
        out = out.replace("……", "…");
    }
    while out.contains("…?")
        || out.contains("…!")
        || out.contains("… ?")
        || out.contains("… !")
    {
        out = out
            .replace("…?", "?")
            .replace("…!", "!")
            .replace("… ?", "?")
            .replace("… !", "!");
    }
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    out = out
        .chars()
        .map(|c| if is_dash_punctuation(c) { '-' } else { c })
        .collect();
    for (from, to) in [
        ("…", ", "),
        ("～", ""),
        ("~", ""),
        ("：", ", "),
        ("，", ", "),
        ("。", "."),
        ("！", "!"),
        ("？", "?"),
        ("；", ", "),
        ("、", ", "),
        ("▼", ""),
        (":", ","),
        (" ,", ","),
        ("“", "\""),
        ("”", "\""),
        ("‘", "'"),
        ("’", "'"),
    ] {
        out = out.replace(from, to);
    }
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // A run of commas or a comma before ?/! is a pause, not a spoken comma.
    loop {
        let next = out
            .replace(", ,", ",")
            .replace(",,", ",")
            .replace(", ?", "?")
            .replace(", !", "!")
            .replace(",?", "?")
            .replace(",!", "!");
        if next == out {
            break;
        }
        out = next;
    }
    // Collapse repeated dashes left by stretched or doubled marks.
    let mut collapsed = String::with_capacity(out.len());
    let mut last_dash = false;
    for ch in out.chars() {
        if ch == '-' {
            if last_dash {
                continue;
            }
            last_dash = true;
        } else {
            last_dash = false;
        }
        collapsed.push(ch);
    }
    out = collapsed;
    // A dash touching sentence punctuation is a pause, not a spoken word.
    for mark in ['?', '!', '.', ','] {
        out = out.replace(&format!("-{mark}"), &mark.to_string());
    }
    // A leading dash is a speech marker. A negative number keeps its sign.
    if let Some(rest) = out.strip_prefix('-') {
        let rest = rest.trim_start();
        if !rest.starts_with(|c: char| c.is_ascii_digit()) {
            out = rest.to_string();
        }
    }
    // Strip balanced outer quotes so short dialogue lines don't prompt
    // Chatterbox to hallucinate trailing attribution ("... she said").
    loop {
        let trimmed = out.trim();
        let unwrapped = trimmed
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
        match unwrapped {
            Some(inner) => out = inner.trim().to_string(),
            None => break,
        }
    }
    // A leading ellipsis or stray leading punctuation is never spoken.
    out = out
        .trim_start_matches(|c: char| {
            matches!(c, ',' | '.' | ';' | ':' | '?' | '!') || c.is_whitespace()
        })
        .to_string();
    for mark in [',', '.', '!', '?'] {
        out = out.replace(&format!(" {mark}"), &mark.to_string());
    }
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(first) = out.chars().next() {
        if first.is_lowercase() {
            let upper: String = first.to_uppercase().collect();
            out.replace_range(..first.len_utf8(), &upper);
        }
    }
    if out.is_empty() {
        return "You need to add some text for me to talk.".into();
    }
    if !out.ends_with(['.', '!', '?', '-', ',']) {
        out.push('.');
    }
    out
}

/// Dash punctuation the tokenizer does not know; the prompt writes ASCII `-`.
fn is_dash_punctuation(c: char) -> bool {
    matches!(
        c,
        '‐' | '‑' | '‒' | '–' | '—' | '―' | '−' | '﹘' | '﹣' | '－'
    )
}

/// Validate engine expression directives against Chatterbox's tag vocabulary.
pub(super) fn expression_prefix(expression: &[String]) -> Result<String> {
    let mut tags = Vec::with_capacity(expression.len());
    for raw in expression {
        let Some(tag) = parse_expression_tag(raw) else {
            bail!("unsupported Chatterbox expression tag {raw:?}");
        };
        tags.push(tag);
    }
    Ok(tags
        .iter()
        .map(ParalinguisticTag::as_str)
        .collect::<Vec<_>>()
        .join(" "))
}

pub(super) fn parse_expression_tag(tag: &str) -> Option<ParalinguisticTag> {
    Some(match tag {
        "[angry]" => ParalinguisticTag::Angry,
        "[fear]" => ParalinguisticTag::Fear,
        "[surprised]" => ParalinguisticTag::Surprised,
        "[whispering]" => ParalinguisticTag::Whispering,
        "[advertisement]" => ParalinguisticTag::Advertisement,
        "[dramatic]" => ParalinguisticTag::Dramatic,
        "[narration]" => ParalinguisticTag::Narration,
        "[crying]" => ParalinguisticTag::Crying,
        "[happy]" => ParalinguisticTag::Happy,
        "[sarcastic]" => ParalinguisticTag::Sarcastic,
        "[clear throat]" => ParalinguisticTag::ClearThroat,
        "[sigh]" => ParalinguisticTag::Sigh,
        "[shush]" => ParalinguisticTag::Shush,
        "[cough]" => ParalinguisticTag::Cough,
        "[groan]" => ParalinguisticTag::Groan,
        "[sniff]" => ParalinguisticTag::Sniff,
        "[gasp]" => ParalinguisticTag::Gasp,
        "[chuckle]" => ParalinguisticTag::Chuckle,
        "[laugh]" => ParalinguisticTag::Laugh,
        _ => return None,
    })
}

/// Validate client directives before synthesis, so a bad tag is a 400.
pub(crate) fn validate_expression(expression: &[String]) -> Result<()> {
    expression_prefix(expression).map(|_| ())
}

pub(super) fn expression_input(prefix: &str, chunk: &str) -> String {
    if prefix.is_empty() {
        chunk.to_string()
    } else {
        format!("{prefix} {chunk}")
    }
}

pub(super) fn tagged_chunks(text: &str, prefix: &str) -> Vec<String> {
    split_chunks(text)
        .into_iter()
        .map(|chunk| expression_input(prefix, &chunk))
        .collect()
}

/// Split cleaned text into model-sized chunks, keeping bracket tags whole and
/// preferring sentence then clause boundaries.
pub(super) fn split_chunks(text: &str) -> Vec<String> {
    let units = word_units(text);
    if units.is_empty() {
        return vec![text.to_string()];
    }
    let mut sentences: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for unit in units {
        let end = ends_sentence(&unit);
        current.push(unit);
        if end {
            sentences.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        sentences.push(current);
    }
    let mut chunks: Vec<String> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for sentence in sentences {
        if sentence.len() > MAX_CHUNK_WORDS {
            if !current.is_empty() {
                chunks.push(current.join(" "));
                current.clear();
            }
            chunks.extend(split_long_sentence(sentence));
            continue;
        }
        if !current.is_empty() && current.len() + sentence.len() > MAX_CHUNK_WORDS {
            chunks.push(current.join(" "));
            current.clear();
        }
        current.extend(sentence);
    }
    if !current.is_empty() {
        chunks.push(current.join(" "));
    }
    if chunks.is_empty() {
        chunks.push(text.to_string());
    }
    chunks
}

pub(super) fn word_units(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < text.len() {
        let ch = text[i..].chars().next().unwrap_or(' ');
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        if ch == '[' {
            if let Some(rel) = text[i + 1..].find(']') {
                let mut end = i + 1 + rel + 1;
                while end < text.len() {
                    let next = text[end..].chars().next().unwrap_or(' ');
                    if next.is_whitespace() || next == '[' || next.is_alphanumeric() {
                        break;
                    }
                    end += next.len_utf8();
                }
                out.push(text[i..end].to_string());
                i = end;
                continue;
            }
            out.push("[".into());
            i += 1;
            continue;
        }
        let start = i;
        while i < text.len() {
            let next = text[i..].chars().next().unwrap_or(' ');
            if next.is_whitespace() || next == '[' {
                break;
            }
            i += next.len_utf8();
        }
        if i > start {
            out.push(text[start..i].to_string());
        }
    }
    out
}

fn ends_sentence(unit: &str) -> bool {
    unit.trim_end_matches(['"', '”', '\'', '’', ')', ']'])
        .ends_with(['.', '!', '?'])
}

fn is_clause_end(unit: &str) -> bool {
    unit.trim_end_matches(['"', '”', '\'', '’', ')', ']'])
        .ends_with([',', ';', ':', '-'])
}

fn ensure_chunk_punct(chunk: &mut String) {
    let trimmed = chunk
        .trim_end()
        .trim_end_matches(['"', '”', '\'', '’', ')', ']']);
    if !trimmed.ends_with(['.', '!', '?', ',', ';', ':', '-']) {
        chunk.push(',');
    }
}

pub(super) fn pause_after_chunk(chunk: &str) -> f64 {
    let trimmed = chunk
        .trim_end()
        .trim_end_matches(['"', '”', '\'', '’', ')', ']']);
    if trimmed.ends_with(['.', '!', '?']) {
        f64::from(CHUNK_PAUSE_SECS)
    } else {
        CLAUSE_PAUSE_SECS
    }
}

fn split_long_sentence(units: Vec<String>) -> Vec<String> {
    if units.len() <= MAX_CHUNK_WORDS + CHUNK_TAIL_SLACK {
        return vec![units.join(" ")];
    }
    let mut chunks = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for unit in units {
        if current.len() >= MAX_CHUNK_WORDS {
            // Prefer a back-half clause boundary, else fall back to any earlier clause before hard-cutting.
            let last = current.iter().rposition(|w| is_clause_end(w));
            let cut = last
                .filter(|&i| i + 1 >= MAX_CHUNK_WORDS / 2)
                .or(last)
                .map(|i| i + 1);
            let tail = match cut {
                Some(cut) => current.split_off(cut),
                None => Vec::new(),
            };
            let mut emitted = current.join(" ");
            ensure_chunk_punct(&mut emitted);
            chunks.push(emitted);
            current = tail;
        }
        current.push(unit);
    }
    if !current.is_empty() {
        if current.len() <= CHUNK_TAIL_SLACK {
            if let Some(prev) = chunks.last_mut() {
                prev.push(' ');
                prev.push_str(&current.join(" "));
                return chunks;
            }
        }
        chunks.push(current.join(" "));
    }
    chunks
}
