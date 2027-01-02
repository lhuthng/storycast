use super::*;

pub(super) fn check_sound_cues(
    unit: &Unit,
    value: &Value,
    chain: &Chain,
    input: &Value,
) -> Result<(), String> {
    let Unit::Chapter { id: chapter } = *unit else {
        return Err("SoundCues runs on a chapter".to_owned());
    };
    let cues: SoundCues =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a SoundCues: {e}"))?;
    if cues.chapter != chapter {
        return Err(format!(
            "SoundCues names chapter {}, not {chapter}",
            cues.chapter
        ));
    }
    let parts: Vec<StagedPart> =
        serde_json::from_value(input.get("StagedPart").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("not a list of StagedPart: {e}"))?;
    let lines: BTreeMap<LineId, usize> = parts
        .iter()
        .flat_map(|part| {
            part.lines
                .iter()
                .map(|line| (line.id, line.text.chars().count()))
        })
        .collect();
    check_cues(chain, &cues.cues, &lines)
}


pub(super) fn check_script(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    input: &Value,
    chain: &Chain,
) -> Result<(), String> {
    let Unit::Chapter { id: chapter } = *unit else {
        return Err("Script runs on a chapter".to_owned());
    };
    let script: Script =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a Script: {e}"))?;
    if script.chapter != chapter {
        return Err(format!(
            "Script names chapter {}, not {chapter}",
            script.chapter
        ));
    }
    let parts: Vec<PreparedPart> =
        serde_json::from_value(input.get("PreparedPart").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("not a list of PreparedPart: {e}"))?;
    let mut events: HashMap<EventId, (usize, usize, Event)> = HashMap::new();
    for (part_at, part) in parts.iter().enumerate() {
        if part.id.chapter != chapter {
            return Err(format!("part {} is not of chapter {chapter}", part.id));
        }
        for (at, event) in part.events.iter().enumerate() {
            if event.id.chapter != chapter {
                return Err(format!("event {} is not of chapter {chapter}", event.id));
            }
            events.insert(event.id, (part_at, at, event.clone()));
        }
    }
    let mut thought_ids: HashSet<EventId> = HashSet::new();
    for part in &parts {
        let part_unit = Unit::Part { id: part.id };
        if let Some(record) = ws.ledger().current("Attribution", &part_unit) {
            if let Ok(attribution) = ws.store().get_json::<Attribution>(&record.hash) {
                thought_ids.extend(attribution.thoughts);
            }
        }
    }
    let mut seen: HashMap<EventId, u32> = HashMap::new();
    let mut last: Option<(usize, usize)> = None;
    let mut anonymous: HashSet<u32> = HashSet::new();
    let mut next_anonymous = 1u32;
    let mut line_ids: HashSet<LineId> = HashSet::new();
    let mut prev_sources: Option<Vec<EventId>> = None;
    let mut prev_group_first_id: Option<LineId> = None;
    let mut prev_group_text = String::new();
    let mut prev_source_text = String::new();
    let flush_group =
        |fid: Option<LineId>, group_text: &str, source_text: &str| -> Result<(), String> {
            if let Some(id) = fid {
                let norm_group: String = group_text.chars().filter(|c| !c.is_whitespace()).collect();
                let norm_src: String = source_text.chars().filter(|c| !c.is_whitespace()).collect();
                if norm_group != norm_src {
                    return Err(format!("line {id} text differs from its sources"));
                }
            }
            Ok(())
        };
    for line in &script.lines {
        if !line_ids.insert(line.id) {
            return Err(format!("duplicate line id {}", line.id));
        }
        if line.sources.is_empty() {
            return Err(format!("line {} has no sources", line.id));
        }
        match line.speaker {
            Speaker::Entity { .. } | Speaker::Narrator => {}
            Speaker::Anonymous { chapter: c, n } => {
                if c != script.chapter {
                    return Err(format!(
                        "line {} has an anonymous speaker of chapter {c}",
                        line.id
                    ));
                }
                if n < 1 {
                    return Err("an anonymous number starts at 1".to_owned());
                }
            }
            Speaker::Unnumbered { .. } => {
                return Err(format!("line {} has an Unnumbered speaker", line.id));
            }
        }
        if prev_sources.as_deref() == Some(line.sources.as_slice()) {
            prev_group_text.push_str(&line.text);
            check_tokens(line)?;
            continue;
        }
        flush_group(prev_group_first_id, &prev_group_text, &prev_source_text)?;

        let mut part_at: Option<usize> = None;
        let mut end: Option<usize> = None;
        let mut text = String::new();
        for source in &line.sources {
            let Some((at_part, at_event, event)) = events.get(source) else {
                return Err(format!("line {} names unknown event {source}", line.id));
            };
            if let Some(first) = part_at {
                if *at_part != first {
                    return Err(format!("line {} crosses parts", line.id));
                }
            } else {
                part_at = Some(*at_part);
            }
            if let Some(previous) = end {
                if *at_event != previous + 1 {
                    return Err(format!(
                        "line {} sources are not a consecutive run in part order",
                        line.id
                    ));
                }
            } else if last.is_some_and(|(last_part, last_event)| {
                (*at_part, *at_event) <= (last_part, last_event)
            }) {
                return Err("lines are not in part and event order".to_owned());
            }
            end = Some(*at_event);
            *seen.entry(*source).or_default() += 1;
            text.push_str(&event.text);
            check_role(event, line.speaker, thought_ids.contains(source))?;
        }
        if line.id != line.sources[0] {
            return Err(format!(
                "line id {} is not its first source {}",
                line.id, line.sources[0]
            ));
        }
        prev_sources = Some(line.sources.clone());
        prev_group_first_id = Some(line.id);
        prev_group_text = line.text.clone();
        prev_source_text = text;
        if let Speaker::Anonymous { n, .. } = line.speaker {
            if anonymous.insert(n) {
                if n != next_anonymous {
                    return Err("anonymous numbers are not in first-appearance order".to_owned());
                }
                next_anonymous += 1;
            }
        }
        check_tokens(line)?;
        last = Some((
            part_at.expect("sources is non-empty"),
            end.expect("sources is non-empty"),
        ));
    }
    flush_group(prev_group_first_id, &prev_group_text, &prev_source_text)?;
    for dropped in &script.dropped {
        if !events.contains_key(&dropped.event) {
            return Err(format!(
                "dropped event {} is not in this chapter",
                dropped.event
            ));
        }
        if dropped.reason.trim().is_empty() {
            return Err(format!("dropped event {} has no reason", dropped.event));
        }
        *seen.entry(dropped.event).or_default() += 1;
    }
    for event in events.keys() {
        let count = seen.get(event).copied().unwrap_or(0);
        if count != 1 {
            return Err(format!("event {event} appears {count} times, not once"));
        }
    }
    let lines: BTreeMap<LineId, usize> = script
        .lines
        .iter()
        .map(|line| (line.id, line.text.chars().count()))
        .collect();
    check_cues(chain, &script.cues, &lines)?;
    Ok(())
}
