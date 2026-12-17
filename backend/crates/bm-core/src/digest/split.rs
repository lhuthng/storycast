//! Split staged speakable lines that are too long for one TTS take.

use super::prepare::narration_sentences;
use serde_json::{json, Value};

/// TTS speaks one line per take; past this many characters the audio drifts.
pub(crate) const MAX_LINE_CHARS: usize = 280;

/// Split every speakable segment longer than `max_chars` at sentence bounds,
/// falling back to word bounds for one long sentence. The words stay unchanged;
/// each part copies the segment's fields so validation still sees one source
/// span, speaker, and mood.
pub(crate) fn split_long_segments(data: &mut Value, max_chars: usize) -> usize {
    let Some(segments) = data.get_mut("segments").and_then(Value::as_array_mut) else {
        return 0;
    };
    let mut out = Vec::with_capacity(segments.len());
    let mut splits = 0usize;
    for segment in segments.iter() {
        if crate::util::is_sound_item(segment) {
            out.push(segment.clone());
            continue;
        }
        let Some(text) = segment.get("text").and_then(Value::as_str) else {
            out.push(segment.clone());
            continue;
        };
        if text.chars().count() <= max_chars {
            out.push(segment.clone());
            continue;
        }
        let parts = split_text(text, max_chars);
        let replaces = segment
            .get("nonverbal")
            .and_then(|n| n.get("replaces"))
            .and_then(Value::as_str);
        if parts.len() <= 1 || replaces.is_some_and(|r| !parts.iter().any(|p| p.contains(r))) {
            out.push(segment.clone());
            continue;
        }
        splits += parts.len() - 1;
        for part in parts {
            let mut item = segment.clone();
            item["text"] = json!(part);
            // Only the piece holding the replaced words declares the sound.
            if let (Some(r), Some(obj)) = (replaces, item.as_object_mut()) {
                if !part.contains(r) {
                    obj.remove("nonverbal");
                }
            }
            out.push(item);
        }
    }
    *segments = out;
    splits
}

fn split_text(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return vec![trimmed.to_string()];
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    let push_piece = |piece: String, parts: &mut Vec<String>, current: &mut String| {
        if current.is_empty() {
            *current = piece;
        } else if current.chars().count() + 1 + piece.chars().count() <= max_chars {
            current.push(' ');
            current.push_str(&piece);
        } else {
            parts.push(std::mem::take(current));
            *current = piece;
        }
    };
    for (from, to) in narration_sentences(trimmed) {
        let sentence = trimmed[from..to].trim();
        if sentence.is_empty() {
            continue;
        }
        if sentence.chars().count() <= max_chars {
            push_piece(sentence.to_string(), &mut parts, &mut current);
            continue;
        }
        for word in sentence.split_whitespace() {
            push_piece(word.to_string(), &mut parts, &mut current);
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

#[cfg(test)]
mod tests;
