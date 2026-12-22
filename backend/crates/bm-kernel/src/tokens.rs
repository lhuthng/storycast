//! The tokens of a Lua file, so a function's code can be hashed without its
//! comments and its whitespace.

use crate::keys::{sha256, Hash32, KeyBuilder};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lexeme {
    Word(String),
    Number(String),
    Text(Vec<u8>),
    Symbol(String),
}

/// Every symbol of Lua, the longest first.
const SYMBOLS: [&str; 33] = [
    "...", "..", "::", "<<", ">>", "//", "==", "~=", "<=", ">=", "+", "-", "*", "/", "%", "^", "#",
    "&", "~", "|", "<", ">", "=", "(", ")", "{", "}", "[", "]", ";", ":", ",", ".",
];

/// The tokens of `source`, in order; a string literal is its bytes.
pub fn tokens(source: &str) -> Result<Vec<Lexeme>, String> {
    let b = source.as_bytes();
    let mut at = 0;
    let mut out = Vec::new();
    while at < b.len() {
        let c = b[at];
        if is_space(c) {
            at += 1;
        } else if c == b'-' && b.get(at + 1) == Some(&b'-') {
            at = match long_open(b, at + 2) {
                Some((level, body)) => long_close(b, body, level)
                    .ok_or_else(|| "a comment that never ends".to_owned())?,
                None => end_of_line(b, at + 2),
            };
        } else if let Some((level, body)) = long_open(b, at) {
            let end = long_close(b, body, level)
                .ok_or_else(|| "a long string that never ends".to_owned())?;
            let mut text = &b[body..end - level - 2];
            if text.starts_with(b"\r\n") {
                text = &text[2..];
            } else if text.starts_with(b"\n") {
                text = &text[1..];
            }
            out.push(Lexeme::Text(text.to_vec()));
            at = end;
        } else if c == b'"' || c == b'\'' {
            let (text, end) = short_string(b, at)?;
            out.push(Lexeme::Text(text));
            at = end;
        } else if c.is_ascii_digit() {
            let end = number_end(b, at);
            out.push(Lexeme::Number(source[at..end].to_owned()));
            at = end;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let end = at
                + b[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                    .count();
            out.push(Lexeme::Word(source[at..end].to_owned()));
            at = end;
        } else if let Some(symbol) = SYMBOLS.iter().find(|s| b[at..].starts_with(s.as_bytes())) {
            out.push(Lexeme::Symbol((*symbol).to_owned()));
            at += symbol.len();
        } else {
            return Err(format!("a character Lua does not use, at byte {at}"));
        }
    }
    Ok(out)
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// A long bracket that starts at `at`: its level and where its content starts.
fn long_open(b: &[u8], at: usize) -> Option<(usize, usize)> {
    if *b.get(at)? != b'[' {
        return None;
    }
    let level = b[at + 1..].iter().take_while(|c| **c == b'=').count();
    (*b.get(at + 1 + level)? == b'[').then_some((level, at + 2 + level))
}

/// Where the long bracket of this level closes: the offset just past it.
fn long_close(b: &[u8], from: usize, level: usize) -> Option<usize> {
    let mut close = vec![b']'];
    close.extend(std::iter::repeat_n(b'=', level));
    close.push(b']');
    (from..b.len())
        .find(|&at| b[at..].starts_with(&close))
        .map(|at| at + close.len())
}

/// A short string's bytes and where it ends.
fn short_string(b: &[u8], at: usize) -> Result<(Vec<u8>, usize), String> {
    let quote = b[at];
    let mut text = Vec::new();
    let mut i = at + 1;
    loop {
        let c = *b.get(i).ok_or("a string that never ends")?;
        match c {
            b'\\' => {
                i += 1;
                i = escape(b, i, &mut text)?;
            }
            b'\n' | b'\r' => return Err("a string that runs past the end of its line".to_owned()),
            c if c == quote => return Ok((text, i + 1)),
            c => {
                // The source is UTF-8, so a lead byte says how long the character is.
                let len = c.leading_ones().max(1) as usize;
                text.extend_from_slice(&b[i..i + len]);
                i += len - 1;
            }
        }
        i += 1;
    }
}

/// One escape: the byte after the backslash is at `at`. Returns the byte the
/// escape ends on.
fn escape(b: &[u8], at: usize, text: &mut Vec<u8>) -> Result<usize, String> {
    let e = *b.get(at).ok_or("a string that ends on a backslash")?;
    match e {
        b'a' => text.push(7),
        b'b' => text.push(8),
        b'f' => text.push(12),
        b'n' | b'\n' => text.push(10),
        b'r' => text.push(13),
        b't' => text.push(9),
        b'v' => text.push(11),
        b'\\' | b'"' | b'\'' => text.push(e),
        b'\r' => {
            text.push(10);
            if b.get(at + 1) == Some(&b'\n') {
                return Ok(at + 1);
            }
        }
        b'x' => {
            let digits = b
                .get(at + 1..at + 3)
                .ok_or("an \\x escape that is cut short")?;
            let hex = std::str::from_utf8(digits)
                .map_err(|_| "an \\x escape needs hex digits".to_owned())?;
            text.push(
                u8::from_str_radix(hex, 16)
                    .map_err(|_| "an \\x escape needs hex digits".to_string())?,
            );
            return Ok(at + 2);
        }
        b'u' => {
            if b.get(at + 1) != Some(&b'{') {
                return Err("a \\u escape needs braces".to_owned());
            }
            let end = (at + 2..b.len())
                .find(|&k| b[k] == b'}')
                .ok_or_else(|| "a \\u escape that never ends".to_owned())?;
            let hex = std::str::from_utf8(&b[at + 2..end])
                .map_err(|_| "a \\u escape needs hex digits".to_owned())?;
            let point = u32::from_str_radix(hex, 16)
                .map_err(|_| "a \\u escape needs hex digits".to_string())?;
            let ch =
                char::from_u32(point).ok_or_else(|| "a \\u escape outside Unicode".to_owned())?;
            let mut buf = [0u8; 4];
            text.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            return Ok(end);
        }
        b'z' => {
            let mut k = at + 1;
            while b.get(k).is_some_and(|c| is_space(*c)) {
                k += 1;
            }
            return Ok(k - 1);
        }
        b'0'..=b'9' => {
            let digits = b[at..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .take(3)
                .count();
            let value = std::str::from_utf8(&b[at..at + digits])
                .map_err(|_| "a bad decimal escape".to_owned())?;
            text.push(
                value
                    .parse()
                    .map_err(|_| "a decimal escape past 255".to_string())?,
            );
            return Ok(at + digits - 1);
        }
        _ => return Err(format!("an unknown escape, \\{}", e as char)),
    }
    Ok(at)
}

/// Where the number that starts at `at` ends. `1..2` is three tokens.
fn number_end(b: &[u8], at: usize) -> usize {
    let hex = b[at] == b'0' && matches!(b.get(at + 1), Some(b'x' | b'X'));
    let digit = |c: u8| c.is_ascii_digit() || (hex && c.is_ascii_hexdigit());
    let mut i = at + if hex { 2 } else { 0 };
    while b.get(i).is_some_and(|c| digit(*c)) {
        i += 1;
    }
    if b.get(i) == Some(&b'.') && b.get(i + 1) != Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(|c| digit(*c)) {
            i += 1;
        }
    }
    let exponent = |c: u8| {
        if hex {
            matches!(c, b'p' | b'P')
        } else {
            matches!(c, b'e' | b'E')
        }
    };
    if b.get(i).is_some_and(|c| exponent(*c)) {
        i += 1;
        if b.get(i).is_some_and(|c| matches!(c, b'+' | b'-')) {
            i += 1;
        }
        while b.get(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
    }
    i
}

fn end_of_line(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|c| *c == b'\n')
        .map_or(b.len(), |at| from + at + 1)
}

/// The hash of a function's code: its tokens, so a comment or a reindentation
/// changes no key.
pub fn hash(source: &str) -> Result<Hash32, String> {
    Ok(hash_tokens(&tokens(source)?))
}

/// The hash of a Lua file with some fields of its returned table left out,
/// so editing a script's `summary` or `tags` changes no key.
pub fn hash_stripped(source: &str, fields: &[&str]) -> Result<Hash32, String> {
    Ok(hash_tokens(&strip_fields(&tokens(source)?, fields)))
}

fn hash_tokens(tokens: &[Lexeme]) -> Hash32 {
    let mut builder = KeyBuilder::new();
    for token in tokens {
        let (tag, bytes): (u8, &[u8]) = match token {
            Lexeme::Word(w) => (b'w', w.as_bytes()),
            Lexeme::Number(n) => (b'n', n.as_bytes()),
            Lexeme::Text(t) => (b's', t),
            Lexeme::Symbol(s) => (b'o', s.as_bytes()),
        };
        builder = builder.field(&[tag]).field(bytes);
    }
    sha256(&builder.bytes())
}

/// The tokens of the last `return { ... }` at the top level, with the named
/// fields removed from that returned table.
fn strip_fields(tokens: &[Lexeme], fields: &[&str]) -> Vec<Lexeme> {
    let mut found = None;
    let mut depth = 0i64;
    for at in 0..tokens.len().saturating_sub(1) {
        match &tokens[at] {
            Lexeme::Symbol(s) if s == "{" || s == "(" || s == "[" => depth += 1,
            Lexeme::Symbol(s) if s == "}" || s == ")" || s == "]" => depth -= 1,
            Lexeme::Word(w)
                if depth == 0
                    && w == "return"
                    && matches!(&tokens[at + 1], Lexeme::Symbol(s) if s == "{") =>
            {
                found = Some(at);
            }
            _ => {}
        }
    }
    let Some(start) = found else {
        return tokens.to_vec();
    };
    let mut out = tokens[..=start + 1].to_vec();
    let mut at = start + 2;
    let mut depth = 1i64;
    while at < tokens.len() {
        let token = &tokens[at];
        if depth == 1 {
            let after_delimiter =
                matches!(out.last(), Some(Lexeme::Symbol(s)) if s == "{" || s == "," || s == ";");
            if after_delimiter
                && matches!(token, Lexeme::Word(name) if fields.contains(&name.as_str()))
                && matches!(tokens.get(at + 1), Some(Lexeme::Symbol(s)) if s == "=")
            {
                at += 2;
                let mut inner = 0i64;
                while at < tokens.len() {
                    match &tokens[at] {
                        Lexeme::Symbol(s) if s == "{" || s == "(" || s == "[" => {
                            inner += 1;
                            at += 1;
                        }
                        Lexeme::Symbol(s) if s == "}" || s == ")" || s == "]" => {
                            if inner == 0 {
                                break;
                            }
                            inner -= 1;
                            at += 1;
                        }
                        Lexeme::Symbol(s) if s == "," && inner == 0 => {
                            at += 1;
                            break;
                        }
                        _ => at += 1,
                    }
                }
                continue;
            }
        }
        match token {
            Lexeme::Symbol(s) if s == "{" || s == "(" || s == "[" => depth += 1,
            Lexeme::Symbol(s) if s == "}" || s == ")" || s == "]" => depth -= 1,
            _ => {}
        }
        out.push(token.clone());
        at += 1;
    }
    out
}

#[cfg(test)]
mod tests;
