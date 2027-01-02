//! The ledger data that `digest.assemble` reads beside its inputs (spec §4, §22).

use serde_json::{json, Value};

use std::collections::{BTreeMap, BTreeSet};

use crate::contracts::{
    Anchor, Attribution, CueKind, Edge, Line, LinePos, Script, StagedPart, Warning,
};
use crate::ids::{EventId, LineId, Unit};
use crate::workspace::Workspace;

/// Splits lines that carry mid-line `CueKind::Hit` anchors into separate
/// sequential `Line`s so each half renders as its own un-stitched `Take` with
/// the `hit` anchored to the end of the preceding piece.
pub(super) fn split_midline_hits(script: &mut Script) {
    let mut split_offsets: BTreeMap<LineId, BTreeSet<usize>> = BTreeMap::new();
    let line_lens: BTreeMap<LineId, usize> = script
        .lines
        .iter()
        .map(|l| (l.id, l.text.chars().count()))
        .collect();

    for cue in &script.cues {
        if cue.kind != CueKind::Hit {
            continue;
        }
        if let Anchor::Line {
            line,
            pos: LinePos::Offset(off),
        } = cue.anchor
        {
            let Some(&len) = line_lens.get(&line) else {
                continue;
            };
            if off > 0 && off < len {
                split_offsets.entry(line).or_default().insert(off);
            }
        }
    }

    if split_offsets.is_empty() {
        return;
    }

    let mut next_n = script.lines.iter().map(|l| l.id.n).max().unwrap_or(0) + 1;
    // Map original line_id -> list of (piece_id, start_char, end_char).
    let mut pieces_by_line: BTreeMap<LineId, Vec<(LineId, usize, usize)>> = BTreeMap::new();
    let mut new_lines: Vec<Line> = Vec::with_capacity(script.lines.len() + split_offsets.len());

    for line in script.lines.drain(..) {
        let Some(offsets) = split_offsets.get(&line.id) else {
            new_lines.push(line);
            continue;
        };
        let chars: Vec<char> = line.text.chars().collect();
        let len = chars.len();
        let mut bounds: Vec<usize> = Vec::with_capacity(offsets.len() + 2);
        bounds.push(0);
        for &o in offsets {
            if o > 0 && o < len {
                bounds.push(o);
            }
        }
        bounds.push(len);

        let mut line_pieces: Vec<(LineId, usize, usize)> = Vec::new();
        for (idx, pair) in bounds.windows(2).enumerate() {
            let (raw_start, raw_end) = (pair[0], pair[1]);
            // Trim surrounding whitespace while tracking exact char positions.
            let mut s = raw_start;
            while s < raw_end && chars[s].is_whitespace() {
                s += 1;
            }
            let mut e = raw_end;
            while e > s && chars[e - 1].is_whitespace() {
                e -= 1;
            }
            let piece_text: String = chars[s..e].iter().collect();
            if piece_text.is_empty() {
                continue;
            }
            let piece_id = if idx == 0 || line_pieces.is_empty() {
                line.id
            } else {
                let id = EventId {
                    chapter: line.id.chapter,
                    n: next_n,
                };
                next_n += 1;
                id
            };
            line_pieces.push((piece_id, raw_start, raw_end));
            new_lines.push(Line {
                id: piece_id,
                sources: line.sources.clone(),
                speaker: line.speaker,
                text: piece_text,
                mood: line.mood.clone(),
                tokens: Vec::new(),
            });
        }
        if line_pieces.is_empty() {
            new_lines.push(line);
        } else {
            pieces_by_line.insert(line.id, line_pieces);
        }
    }

    script.lines = new_lines;

    // Remap all cue anchors onto the split pieces.
    for cue in &mut script.cues {
        let Anchor::Line { line, pos } = cue.anchor else {
            continue;
        };
        let Some(pieces) = pieces_by_line.get(&line) else {
            continue;
        };
        cue.anchor = match pos {
            LinePos::Edge(Edge::Start) => Anchor::Line {
                line: pieces[0].0,
                pos: LinePos::Edge(Edge::Start),
            },
            LinePos::Edge(Edge::End) => Anchor::Line {
                line: pieces[pieces.len() - 1].0,
                pos: LinePos::Edge(Edge::End),
            },
            LinePos::Offset(off) => {
                if cue.kind == CueKind::Hit {
                    // Place the hit cleanly at the End edge of the piece ending at `off`.
                    let before = pieces
                        .iter()
                        .rfind(|&&(_, _, end)| end <= off)
                        .or_else(|| pieces.first())
                        .expect("non-empty pieces");
                    Anchor::Line {
                        line: before.0,
                        pos: LinePos::Edge(Edge::End),
                    }
                } else {
                    // Non-hit (bed/music) stays mid-line on the piece containing `off`.
                    let containing = pieces
                        .iter()
                        .find(|&&(_, start, end)| off >= start && off < end)
                        .or_else(|| pieces.last())
                        .expect("non-empty pieces");
                    let rel = off.saturating_sub(containing.1);
                    if rel == 0 {
                        Anchor::Line {
                            line: containing.0,
                            pos: LinePos::Edge(Edge::Start),
                        }
                    } else {
                        Anchor::Line {
                            line: containing.0,
                            pos: LinePos::Offset(rel),
                        }
                    }
                }
            }
        };
    }
}

/// A warning record from the ledger as the Script shows it.
fn warning_of(value: &Value) -> Warning {
    let code = value
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("warning")
        .to_owned();
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| value.get("why").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string());
    Warning { code, text }
}

/// The anonymous speaker profiles and sound-cue warnings the assemble program
/// needs from the ledger.
pub(super) fn context(ws: &Workspace, unit: &Unit, input: &Value) -> anyhow::Result<Value> {
    let warnings = if input.get("SoundCues").is_some() {
        ws.ledger()
            .current("SoundCues", unit)
            .map_or_else(Vec::new, |record| {
                record.warnings.iter().map(warning_of).collect()
            })
    } else {
        Vec::new()
    };
    let warnings: Vec<Value> = warnings
        .into_iter()
        .map(|warning| json!({ "code": warning.code, "text": warning.text }))
        .collect();
    let staged: Vec<StagedPart> = input
        .get("StagedPart")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let mut profiles = Vec::new();
    for part in &staged {
        let part_unit = Unit::Part { id: part.part };
        let Some(record) = ws.ledger().current("Attribution", &part_unit) else {
            continue;
        };
        let attribution: Attribution = ws.store().get_json(&record.hash)?;
        for entry in &attribution.anonymous {
            profiles.push(json!({
                "part": part.part.to_string(),
                "n": entry.n,
                "profile": entry.profile,
            }));
        }
    }
    Ok(json!({ "profiles": profiles, "warnings": warnings }))
}

#[cfg(test)]
mod tests;
