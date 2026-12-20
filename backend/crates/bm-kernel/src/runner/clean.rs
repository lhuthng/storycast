//! The kernel op behind `crawl.clean`: a crawler's chapter into clean paragraphs.

use crate::contracts::{CrawlResult, SourceText};

/// The named entities story pages use. The numeric ones are read apart.
const NAMED: [(&str, char); 6] = [
    ("&nbsp;", ' '),
    ("&quot;", '"'),
    ("&apos;", '\''),
    ("&lt;", '<'),
    ("&gt;", '>'),
    ("&amp;", '&'),
];

/// What `crawl.clean` does: entities decoded, paragraphs split and trimmed,
/// spacing marks dropped, spaced runs of end marks folded. A site's own
/// furniture is a function's job, not the kernel's.
pub fn clean(input: &CrawlResult) -> SourceText {
    SourceText {
        chapter: input.chapter,
        title: tidy(&decode_entities(&input.title)),
        language: input.language.trim().to_owned(),
        paragraphs: paragraphs(&input.text),
    }
}

/// The paragraphs of a chapter's text. A paragraph made only of end marks is
/// spacing standing where a scene broke, not prose.
fn paragraphs(text: &str) -> Vec<String> {
    decode_entities(text)
        .lines()
        .map(|line| tidy(&fold(line.trim())))
        .filter(|line| !line.is_empty() && !line.chars().all(is_spacing))
        .collect()
}

/// One line without the marks that decorate letters, trimmed.
fn tidy(line: &str) -> String {
    line.chars()
        .filter(|c| !is_decorative_mark(*c))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn is_spacing(c: char) -> bool {
    is_end_mark(c) || c.is_whitespace()
}

/// Decode the entities that show up in story pages: the named few, and the
/// numeric ones in either radix. Anything else keeps its `&`.
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let (decoded, width) = NAMED
            .iter()
            .find_map(|(entity, repl)| tail.strip_prefix(entity).map(|_| (*repl, entity.len())))
            .or_else(|| numeric(tail))
            .unwrap_or(('&', 1));
        out.push(decoded);
        rest = &tail[width..];
    }
    out.push_str(rest);
    out
}

/// A numeric entity at the start of `tail`. Its semicolon comes soon, or what
/// follows the `&` is not an entity.
fn numeric(tail: &str) -> Option<(char, usize)> {
    let semi = tail.find(';').filter(|&at| at < 10)?;
    let body = &tail[..semi];
    let code = match body
        .strip_prefix("&#x")
        .or_else(|| body.strip_prefix("&#X"))
    {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => body.strip_prefix("&#").and_then(|dec| dec.parse().ok()),
    };
    Some((char::from_u32(code?)?, semi + 1))
}

/// Censor and joiner marks that sit on letters without changing the word:
/// soft hyphens, zero-width characters, underlines and strike-throughs.
/// Vietnamese tone marks are not among them.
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

fn is_end_mark(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

/// Dots render as the ellipsis; the other end marks stand for themselves.
fn kind(c: char) -> char {
    if c == '.' {
        '…'
    } else {
        c
    }
}

/// Whitespace-separated runs of end marks fold into one mark of each kind.
/// Machine-translated prose writes `. . .` and `! ! ! ?`; adjacent marks are a
/// writer's style and pass untouched.
fn fold(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if !is_end_mark(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let (kinds, marks, end, spaced) = run(&chars, i);
        if marks >= 2 && spaced {
            out.extend(kinds);
        } else {
            out.extend(&chars[i..end]);
        }
        i = end;
    }
    out
}

/// The run of end marks from `at`: each kind once, in order of appearance; how
/// many marks it holds, where it ends, and whether whitespace came between.
fn run(chars: &[char], at: usize) -> (Vec<char>, u32, usize, bool) {
    let mut kinds = vec![kind(chars[at])];
    let (mut marks, mut spaced, mut i) = (1, false, at + 1);
    loop {
        let mut k = i;
        let mut gap = false;
        while k < chars.len() && chars[k].is_whitespace() {
            gap = true;
            k += 1;
        }
        match chars.get(k) {
            Some(&c) if is_end_mark(c) => {
                spaced |= gap;
                if !kinds.contains(&kind(c)) {
                    kinds.push(kind(c));
                }
                marks += 1;
                i = k + 1;
            }
            _ => return (kinds, marks, i, spaced),
        }
    }
}

#[cfg(test)]
mod tests;
