use super::prompts::PreparedChapter;
use super::*;
/// The tag-query prefix: `tags:slash,sword` asks the pool for the clip that
/// answers the most of those tags, rather than naming one.
const TAGS_PREFIX: &str = "tags:";

/// What one `sound_after`/`stop_after` value asks for at its seam.
pub(crate) enum Seam {
    /// Absent, `none`, or an empty list: nothing fires here.
    Nothing,
    /// The names to fire, in order. A combo is `"cooking,clang"`: the answer
    /// schema is the legacy OpenAPI subset, which has no `anyOf`, so a list
    /// travels as a delimited string. An array is accepted too — a hand-written
    /// script is not decoder-bounded.
    Names(Vec<String>),
    /// Tags the pool answers with its best-matching clip.
    Tags(Vec<String>),
}

/// Read one seam field.
pub(crate) fn seam_value(v: &Value, key: &str) -> Result<Seam> {
    match v {
        Value::Null => Ok(Seam::Nothing),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                anyhow::bail!("`{key}` is empty — omit it where nothing fires");
            }
            match t.strip_prefix(TAGS_PREFIX) {
                Some(query) => Ok(Seam::Tags(tag_query(query, key)?)),
                None => Ok(Seam::Names(names(t.split(','), key)?)),
            }
        }
        Value::Array(items) => {
            let parts = items
                .iter()
                .map(|item| {
                    item.as_str()
                        .ok_or_else(|| anyhow::anyhow!("`{key}` must name sounds as strings"))
                })
                .collect::<Result<Vec<&str>>>()?;
            Ok(Seam::Names(names(parts.into_iter(), key)?))
        }
        _ => anyhow::bail!("`{key}` must be a string of sound names"),
    }
}

/// The names a field lists, in order. An empty one is refused, and a `none`
/// from an answer written before these fields were optional fires nothing.
fn names<'a>(parts: impl Iterator<Item = &'a str>, key: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for part in parts {
        let t = part.trim();
        if t.is_empty() {
            anyhow::bail!("`{key}` names an empty sound — omit it where nothing fires");
        }
        if !t.eq_ignore_ascii_case("none") {
            out.push(t.to_string());
        }
    }
    Ok(out)
}

/// The tags of a `tags:` query, at least one.
fn tag_query(query: &str, key: &str) -> Result<Vec<String>> {
    let tags: Vec<String> = query
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    if tags.is_empty() {
        anyhow::bail!(
            "`{key}` says `{TAGS_PREFIX}` and names no tags — write `tags:slash,sword`, or omit \
             the field where nothing fires"
        );
    }
    Ok(tags)
}

/// Write a chapter's script where every consumer reads it.
pub(crate) fn expand_sound_fields(segments: &[Value]) -> Result<Vec<Value>> {
    let mut out = Vec::with_capacity(segments.len());
    for (i, s) in segments.iter().enumerate() {
        let mut line = s.clone();
        let take = |key: &str, line: &mut Value| -> Option<Value> {
            line.as_object_mut()
                .and_then(|o| o.remove(key))
                .filter(|v| !v.is_null())
        };
        let fields = [
            ("sound_after", take("sound_after", &mut line)),
            ("stop_after", take("stop_after", &mut line)),
        ];
        // Resolve before the line is pushed: a refused value must not leave a
        let mut seams: Vec<(&str, Seam)> = Vec::new();
        for (key, v) in fields {
            let seam = match v {
                Some(v) => {
                    seam_value(&v, key).map_err(|e| anyhow::anyhow!("segment {i}: {e:#}"))?
                }
                None => Seam::Nothing,
            };
            seams.push((key, seam));
        }
        out.push(line);
        // A sound and then its stop, in that order: the pair brackets the line
        for (key, seam) in seams {
            let stop = key == "stop_after";
            match seam {
                Seam::Nothing => {}
                Seam::Names(names) => {
                    for name in names {
                        out.push(if stop {
                            json!({"stop": name})
                        } else {
                            json!({"sound": name})
                        });
                    }
                }
                // One item, not one per tag: the pool picks, not the script.
                Seam::Tags(tags) => out.push(if stop {
                    json!({"stop_tags": tags})
                } else {
                    json!({"sound_tags": tags})
                }),
            }
        }
    }
    Ok(out)
}

/// Fill fields the staging answer carried forward by omission.
pub(crate) fn carry_forward_fields(data: &mut Value, prepared: &PreparedChapter) {
    let source_text: std::collections::HashMap<&str, &str> = prepared
        .events
        .iter()
        .map(|e| (e.id.as_str(), e.text.as_str()))
        .collect();
    let Some(segments) = data.get_mut("segments").and_then(Value::as_array_mut) else {
        return;
    };
    let mut last: std::collections::HashMap<&'static str, Value> = std::collections::HashMap::new();
    for segment in segments.iter_mut() {
        if crate::util::is_sound_item(segment) {
            continue;
        }
        let Some(obj) = segment.as_object_mut() else {
            continue;
        };
        for key in ["mood", "scene", "music"] {
            if field_is_blank(obj, key) {
                if let Some(carried) = last.get(key) {
                    obj.insert(key.to_string(), carried.clone());
                }
            } else {
                last.insert(key, obj.get(key).cloned().unwrap_or(Value::Null));
            }
        }
        if field_is_blank(obj, "text") {
            if let Some(text) = obj
                .get("source_id")
                .and_then(Value::as_str)
                .and_then(|id| source_text.get(id))
            {
                obj.insert("text".into(), json!(*text));
            }
        }
    }

    // The head has nothing to carry from. Give it the first track the chapter
    // names, never a silent opening; `none` only when the chapter names no track.
    let first_track = segments
        .iter()
        .filter(|s| !crate::util::is_sound_item(s))
        .filter_map(|s| s.get("music").and_then(Value::as_str).map(str::trim))
        .find(|m| !m.is_empty() && !m.eq_ignore_ascii_case("none"))
        .map(str::to_string);
    let first_any = segments
        .iter()
        .filter(|s| !crate::util::is_sound_item(s))
        .filter_map(|s| s.get("music").and_then(Value::as_str).map(str::trim))
        .find(|m| !m.is_empty())
        .map(str::to_string);
    if let Some(target) = first_track.or(first_any) {
        for segment in segments.iter_mut() {
            if crate::util::is_sound_item(segment) {
                continue;
            }
            if let Some(obj) = segment.as_object_mut() {
                if field_is_blank(obj, "music") {
                    obj.insert("music".into(), json!(target.clone()));
                }
            }
        }
    }
}

fn is_silent_music(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("none")
}

/// Speech-line music tokens, skipping sound items.
fn music_values(script: &Value) -> Option<Vec<(usize, &str)>> {
    let segments = script.get("segments")?.as_array()?;
    let values: Vec<(usize, &str)> = segments
        .iter()
        .filter(|s| !crate::util::is_sound_item(s))
        .enumerate()
        .filter_map(|(line, s)| {
            s.get("music")
                .and_then(Value::as_str)
                .map(|m| (line, m.trim()))
        })
        .collect();
    (!values.is_empty()).then_some(values)
}

/// Music holes: an opening with no track, a run of `none`, or a one-line hole
/// between two stretches of the same track.
pub(crate) fn music_holes(script: &Value) -> Option<String> {
    let values = music_values(script)?;
    if values.iter().all(|(_, m)| m.is_empty()) {
        return None;
    }
    let mut issues: Vec<String> = Vec::new();
    let lead = values
        .iter()
        .take_while(|(_, m)| is_silent_music(m))
        .count();
    if lead > 0 {
        let lines = if lead == 1 {
            "line 1".to_string()
        } else {
            format!("lines 1-{lead}")
        };
        issues.push(format!(
            "music is `none` on {lines}: start a palette track on line 1, never open a \
             chapter in silence"
        ));
    }
    let mut i = lead;
    while i < values.len() {
        if !is_silent_music(values[i].1) {
            i += 1;
            continue;
        }
        let start = i;
        while i < values.len() && is_silent_music(values[i].1) {
            i += 1;
        }
        let end = i;
        let count = end - start;
        if count >= 2 {
            issues.push(format!(
                "music stays `none` for {count} consecutive lines ({}-{}): keep a track under \
                 ordinary narration and save a dry beat for one line where the story demands it",
                start + 1,
                end
            ));
        } else {
            let prev = values[..start]
                .iter()
                .rev()
                .find_map(|(_, m)| (!m.is_empty() && !is_silent_music(m)).then_some(*m));
            let next = values[end..]
                .iter()
                .find_map(|(_, m)| (!m.is_empty() && !is_silent_music(m)).then_some(*m));
            if let (Some(prev), Some(next)) = (prev, next) {
                if prev.eq_ignore_ascii_case(next) {
                    issues.push(format!(
                        "music drops to `none` at line {} between two `{prev}` stretches: carry \
                         `{prev}` through instead of leaving a hole",
                        start + 1
                    ));
                }
            }
        }
    }
    (!issues.is_empty()).then(|| issues.join(" "))
}

/// Replace the music holes [`music_holes`] complains about: leading silence,
/// runs of `none`, and one-line holes inside the same track. A single dry line
/// between two different tracks is kept.
pub(crate) fn fill_music_holes(data: &mut Value) -> usize {
    let Some(segments) = data.get_mut("segments").and_then(Value::as_array_mut) else {
        return 0;
    };
    let lines: Vec<(usize, String)> = segments
        .iter()
        .enumerate()
        .filter(|(_, s)| !crate::util::is_sound_item(s))
        .filter_map(|(i, s)| {
            s.get("music")
                .and_then(Value::as_str)
                .map(|m| (i, m.trim().to_string()))
        })
        .collect();
    if lines.is_empty() {
        return 0;
    }
    let mut changes: Vec<(usize, String)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !is_silent_music(&lines[i].1) {
            i += 1;
            continue;
        }
        let start = i;
        while i < lines.len() && is_silent_music(&lines[i].1) {
            i += 1;
        }
        let end = i;
        let prev = (0..start)
            .rev()
            .find_map(|j| (!is_silent_music(&lines[j].1)).then_some(lines[j].1.clone()));
        let next = (end..lines.len())
            .find_map(|j| (!is_silent_music(&lines[j].1)).then_some(lines[j].1.clone()));
        let replacement = if start == 0 {
            next.clone()
        } else if end - start >= 2 {
            prev.clone().or(next)
        } else if prev.is_some() && prev == next {
            prev
        } else {
            None
        };
        if let Some(replacement) = replacement {
            for line in &lines[start..end] {
                changes.push((line.0, replacement.clone()));
            }
        }
    }
    for (index, music) in &changes {
        if let Some(obj) = segments[*index].as_object_mut() {
            obj.insert("music".into(), json!(music));
        }
    }
    changes.len()
}

/// Whether a carried field is absent or empty, the two ways a model declines to
pub(crate) fn field_is_blank(obj: &serde_json::Map<String, Value>, key: &str) -> bool {
    match obj.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}
/// Every sound line needs a place and a background track. `music_holes` and
/// `validate_music` both skip an answer that names no music at all, so this
/// gate is what stops a whole chapter shipping with no sound design.
pub(crate) fn missing_sound_fields(script: &Value) -> Option<String> {
    let segments = script.get("segments").and_then(Value::as_array)?;
    let mut missing: Vec<String> = Vec::new();
    for key in ["scene", "music"] {
        let blank = segments
            .iter()
            .filter(|s| !crate::util::is_sound_item(s))
            .enumerate()
            .find(|(_, s)| s.as_object().is_none_or(|obj| field_is_blank(obj, key)))
            .map(|(i, _)| i + 1);
        if let Some(line) = blank {
            missing.push(format!("line {line} has no `{key}`"));
        }
    }
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "sound design is incomplete: {} — state a `scene` label and a `music` token on line 1, \
         and omit them later only to carry them forward",
        missing.join("; ")
    ))
}

/// Four sound-design answers that cannot be right, checked in that order: a
/// blank `scene`/`music` field, a `loop`ed bed started and never stopped, a
/// closed bed that covers too much of the chapter, then a chapter that stages a
/// sound and places none.
pub(crate) fn sound_design_gap(
    script: &Value,
    chapter_text: &str,
    pool: &crate::audio_pool::ClipPool,
    cues: &[String],
) -> Option<String> {
    missing_sound_fields(script)
        .or_else(|| music_holes(script))
        .or_else(|| unclosed_beds(script, pool))
        .or_else(|| overlong_beds(script, pool))
        .or_else(|| silent_design(script, chapter_text, "chapter", cues))
}

/// One bed still open when the script ends, with the seam that opened it: the
/// complaint has to point at words the model wrote, not at a clip it never
/// named.
struct OpenBed {
    name: String,
    /// The 1-based number of the speech line the opening seam follows, as the
    /// sound answer's own ids count them.
    line: usize,
    /// The opening item's index in `segments`, for a deterministic trim.
    at: usize,
    by: OpenedBy,
}

/// How the opening was written: a named clip opens itself, while a query opens
/// every looped clip in the best-matching set, so the complaint must quote it.
enum OpenedBy {
    Named,
    Query(String),
}

fn open_bed_findings(script: &Value, pool: &crate::audio_pool::ClipPool) -> Vec<OpenBed> {
    let Some(segments) = script.get("segments").and_then(|s| s.as_array()) else {
        return Vec::new();
    };
    let mut open: Vec<OpenBed> = Vec::new();
    let mut line = 0usize;
    for (at, item) in segments.iter().enumerate() {
        if !crate::util::is_sound_item(item) {
            line += 1;
            continue;
        }
        if let Some(sound) = item.get("sound").and_then(|v| v.as_str()) {
            if pool.get(sound).map(|e| e.looped).unwrap_or(false)
                && !open.iter().any(|b| b.name == sound)
            {
                open.push(OpenBed {
                    name: sound.to_string(),
                    line,
                    at,
                    by: OpenedBy::Named,
                });
            }
        }
        // A query opens every looped clip it can draw: a bed the pool chose is
        // still a bed, and one nobody stops still stops dead.
        if let Some(tags) = seam_tags(item, "sound_tags") {
            for (name, entry) in crate::audio_pool::candidates(pool, &tags) {
                if entry.looped && !open.iter().any(|b| b.name == name) {
                    open.push(OpenBed {
                        name: name.to_string(),
                        line,
                        at,
                        by: OpenedBy::Query(format!("{TAGS_PREFIX}{}", tags.join(","))),
                    });
                }
            }
        }
        if let Some(stop) = item.get("stop").and_then(|v| v.as_str()) {
            open.retain(|b| b.name != stop);
        }
        // A query closes every open bed whose own tags answer it.
        if let Some(tags) = seam_tags(item, "stop_tags") {
            open.retain(|b| {
                !pool
                    .get(b.name.as_str())
                    .is_some_and(|e| e.tags.iter().any(|t| tags.contains(t)))
            });
        }
    }
    open
}

/// Rule 1 alone: looping beds a script opened and never stopped, **in the order
pub(crate) fn unclosed_beds(script: &Value, pool: &crate::audio_pool::ClipPool) -> Option<String> {
    let open = open_bed_findings(script, pool);
    if open.is_empty() {
        return None;
    }
    Some(
        open.iter()
            .map(|bed| match &bed.by {
                OpenedBy::Named => format!(
                    "{} is a looping bed started after line {} with no `stop_after`: it plays \
                     once and stops dead. Close it on the line where the scene moves on",
                    bed.name, bed.line
                ),
                OpenedBy::Query(query) => format!(
                    "{} is a looping bed your `{}` after line {} opened: a tags query starts \
                     every looped clip in the best-matching set, not just the one you meant, and \
                     a bed nobody stops plays once and stops dead. Name the clip, or write a \
                     `stop_after` for {}",
                    bed.name, query, bed.line, bed.name
                ),
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Rule 1's finding on its own: the looping beds still open when the script
pub(crate) fn open_beds(script: &Value, pool: &crate::audio_pool::ClipPool) -> Vec<String> {
    open_bed_findings(script, pool)
        .into_iter()
        .map(|b| b.name)
        .collect()
}

/// Remove the items that opened each bed still open at the end: the escape
/// hatch for a seam that drifted the same way through every try. The whole seam
/// goes, so a query that drew a closed hit too silences that hit as well; the
/// remaining gates judge what is left.
pub(crate) fn drop_open_bed_openings(
    script: &mut Value,
    pool: &crate::audio_pool::ClipPool,
) -> bool {
    let mut ats: Vec<usize> = open_bed_findings(script, pool)
        .into_iter()
        .map(|b| b.at)
        .collect();
    ats.sort_unstable();
    ats.dedup();
    if ats.is_empty() {
        return false;
    }
    let Some(segments) = script.get_mut("segments").and_then(Value::as_array_mut) else {
        return false;
    };
    for at in ats.into_iter().rev() {
        segments.remove(at);
    }
    true
}

/// A looped bed may cover at most this share of the chapter's speech lines.
const MAX_BED_SHARE: f64 = 0.20;

/// One closed bed that ran past the cap, with the items that bracket it.
struct OverlongBed {
    name: String,
    span: usize,
    lines: usize,
    max: usize,
    /// The speech line the bed opened after.
    open_line: usize,
    stop_at: usize,
}

fn overlong_findings(script: &Value, pool: &crate::audio_pool::ClipPool) -> Vec<OverlongBed> {
    let segments = match script.get("segments").and_then(|s| s.as_array()) {
        Some(s) => s,
        None => return Vec::new(),
    };
    let lines = segments
        .iter()
        .filter(|item| !crate::util::is_sound_item(item))
        .count();
    if lines == 0 {
        return Vec::new();
    }
    let max = (((lines as f64) * MAX_BED_SHARE).ceil() as usize).max(1);
    let mut open: Vec<(String, usize, usize)> = Vec::new();
    let mut out: Vec<OverlongBed> = Vec::new();
    let mut line = 0usize;
    for (at, item) in segments.iter().enumerate() {
        if !crate::util::is_sound_item(item) {
            line += 1;
            continue;
        }
        if let Some(sound) = item.get("sound").and_then(|v| v.as_str()) {
            if pool.get(sound).map(|e| e.looped).unwrap_or(false)
                && !open.iter().any(|(s, _, _)| s == sound)
            {
                open.push((sound.to_string(), line, at));
            }
        }
        if let Some(tags) = seam_tags(item, "sound_tags") {
            for (name, entry) in crate::audio_pool::candidates(pool, &tags) {
                if entry.looped && !open.iter().any(|(s, _, _)| s == name) {
                    open.push((name.to_string(), line, at));
                }
            }
        }
        if let Some(stop) = item.get("stop").and_then(|v| v.as_str()) {
            close_overlong(&mut open, &mut out, stop, line, at, lines, max);
        }
        if let Some(tags) = seam_tags(item, "stop_tags") {
            let names: Vec<String> = open
                .iter()
                .filter(|(name, _, _)| {
                    pool.get(name.as_str())
                        .is_some_and(|e| e.tags.iter().any(|t| tags.contains(t)))
                })
                .map(|(name, _, _)| name.clone())
                .collect();
            for name in names {
                close_overlong(&mut open, &mut out, &name, line, at, lines, max);
            }
        }
    }
    out
}

/// Close one bed and record it when the run exceeded the cap.
fn close_overlong(
    open: &mut Vec<(String, usize, usize)>,
    out: &mut Vec<OverlongBed>,
    name: &str,
    line: usize,
    stop_at: usize,
    lines: usize,
    max: usize,
) {
    let Some(i) = open.iter().position(|(s, _, _)| s == name) else {
        return;
    };
    let (name, start, _) = open.remove(i);
    let span = line.saturating_sub(start);
    if span > max {
        out.push(OverlongBed {
            name,
            span,
            lines,
            max,
            open_line: start,
            stop_at,
        });
    }
}

/// A closed bed that runs too long to be a spot sound. Footsteps left under a
/// whole conversation are the case this gate exists for.
pub(crate) fn overlong_beds(script: &Value, pool: &crate::audio_pool::ClipPool) -> Option<String> {
    let over = overlong_findings(script, pool);
    if over.is_empty() {
        return None;
    }
    Some(format!(
        "{} — a looping bed may cover at most {:.0}% of the chapter. Close it on the line \
         where the action stops, or use a `scene` label for a long place bed",
        over.iter()
            .map(|b| {
                let pct = b.span as f64 / b.lines as f64 * 100.0;
                format!(
                    "{name} runs for {span} of {lines} lines ({pct:.0}%), past the {max}-line cap",
                    name = b.name,
                    span = b.span,
                    lines = b.lines,
                    max = b.max
                )
            })
            .collect::<Vec<_>>()
            .join("; "),
        MAX_BED_SHARE * 100.0
    ))
}

/// The drift repair for a bed that keeps running past the cap: each named bed's
/// stop moves up to the cap line, keeping the sound but shortening the run. A
/// stop shared by several beds lands at the earliest cap, which trims all of
/// them. Returns how many beds were capped.
pub(crate) fn cap_overlong_beds(script: &mut Value, pool: &crate::audio_pool::ClipPool) -> usize {
    let beds = overlong_findings(script, pool);
    if beds.is_empty() {
        return 0;
    }
    // One stop item may close several beds: it moves once, to the earliest cap.
    let mut stop_caps: BTreeMap<usize, usize> = BTreeMap::new();
    for b in &beds {
        let cap_line = (b.open_line + b.max).min(b.lines);
        stop_caps
            .entry(b.stop_at)
            .and_modify(|l| *l = (*l).min(cap_line))
            .or_insert(cap_line);
    }
    let Some(segments) = script.get_mut("segments").and_then(Value::as_array_mut) else {
        return 0;
    };
    let items: Vec<Value> = segments.clone();
    let stops: std::collections::HashMap<usize, Value> = stop_caps
        .keys()
        .map(|&at| (at, items[at].clone()))
        .collect();
    let mut out: Vec<Value> = Vec::with_capacity(items.len());
    let mut line = 0usize;
    for (at, item) in items.iter().enumerate() {
        // The old stop is lifted; it goes back after its cap line.
        if stop_caps.contains_key(&at) {
            continue;
        }
        if !crate::util::is_sound_item(item) {
            line += 1;
        }
        out.push(item.clone());
        if !crate::util::is_sound_item(item) {
            for (&stop_at, &cap) in &stop_caps {
                if cap == line {
                    out.push(stops[&stop_at].clone());
                }
            }
        }
    }
    *segments = out;
    beds.len()
}

/// The tags of a written `sound_tags`/`stop_tags` item, as a list.
fn seam_tags(item: &Value, key: &str) -> Option<Vec<String>> {
    let tags: Vec<String> = item
        .get(key)?
        .as_array()?
        .iter()
        .filter_map(|t| t.as_str())
        .map(str::to_string)
        .collect();
    (!tags.is_empty()).then_some(tags)
}

/// Rule 2 alone: the text stages sounds and this script places none. `cues` is
/// the language's own sweep of rule 10 (the adapter's `sound-cues.json`), so an
/// English chapter is checked against English prose and a missing list simply
/// turns the gate off rather than firing on the wrong words.
pub(crate) fn silent_design(
    script: &Value,
    chapter_text: &str,
    what: &str,
    cues: &[String],
) -> Option<String> {
    let segments = script.get("segments").and_then(|s| s.as_array())?;
    let placed = segments
        .iter()
        .filter(|i| crate::util::is_sound_item(i))
        .count();
    if placed > 0 {
        return None;
    }
    let hit: Vec<&str> = cues
        .iter()
        .map(String::as_str)
        .filter(|c| chapter_text.contains(c))
        .collect();
    if hit.is_empty() {
        return None;
    }
    Some(format!(
        "this {what} stages sounds ({}) and this {what}'s script places none — the last check in \
         rule 10 was skipped. Place a sound for each moment the text stages",
        hit.join(", ")
    ))
}
