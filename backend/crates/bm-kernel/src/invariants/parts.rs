use super::*;

pub(super) fn check_attribution(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    chain: &Chain,
) -> Result<(), String> {
    let Unit::Part { id: part } = *unit else {
        return Err("Attribution runs on a part".to_owned());
    };
    let attribution: Attribution =
        serde_json::from_value(value.clone()).map_err(|e| format!("not an Attribution: {e}"))?;
    if attribution.part != part {
        return Err(format!(
            "Attribution names part {}, not {}",
            attribution.part, part
        ));
    }
    let part_value = prepared(ws, unit)?;
    let event_ids: HashSet<EventId> = part_value.events.iter().map(|e| e.id).collect();
    let events: HashMap<EventId, &Event> = part_value.events.iter().map(|e| (e.id, e)).collect();
    if part_value.events.len() != event_ids.len() {
        return Err("the part has repeated event ids".to_owned());
    }
    let mut counts: HashMap<EventId, u32> = HashMap::new();
    for call in &attribution.speakers {
        if !event_ids.contains(&call.event) {
            return Err(format!(
                "speaker names event {}, which is not in this part",
                call.event
            ));
        }
        *counts.entry(call.event).or_default() += 1;
    }
    for event in &part_value.events {
        let count = counts.get(&event.id).copied().unwrap_or(0);
        if count != 1 {
            return Err(format!(
                "event {} is named by {count} speakers, not 1",
                event.id
            ));
        }
    }
    let mut thoughts = HashSet::new();
    for id in &attribution.thoughts {
        if !event_ids.contains(id) {
            return Err(format!("thought {id} is not an event of this part"));
        }
        if !thoughts.insert(*id) {
            return Err(format!("thought {id} is repeated"));
        }
    }
    let snapshot = snapshot(ws, part.chapter)?;
    let entity_ids: HashSet<_> = snapshot.entities.iter().map(|e| e.id).collect();
    let profiles = chain.profiles();
    let mut anonymous: HashMap<u32, &str> = HashMap::new();
    for entry in &attribution.anonymous {
        if entry.n < 1 {
            return Err("an anonymous number starts at 1".to_owned());
        }
        if anonymous.insert(entry.n, entry.profile.as_str()).is_some() {
            return Err(format!("anonymous entry {} is repeated", entry.n));
        }
        if !profiles.iter().any(|profile| profile == &entry.profile) {
            return Err(format!(
                "anonymous profile {:?} is not declared",
                entry.profile
            ));
        }
    }
    let mut used_anonymous: HashSet<u32> = HashSet::new();
    for call in &attribution.speakers {
        match call.speaker {
            Speaker::Entity { id } => {
                if !entity_ids.contains(&id) {
                    return Err(format!("speaker {id} is not in the bible"));
                }
            }
            Speaker::Narrator => {}
            Speaker::Anonymous { .. } => {
                return Err("Attribution speakers are not Anonymous".to_owned());
            }
            Speaker::Unnumbered { n } => {
                if !anonymous.contains_key(&n) {
                    return Err(format!("anonymous speaker {n} has no anonymous entry"));
                }
                used_anonymous.insert(n);
            }
        }
        check_role(events[&call.event], call.speaker, thoughts.contains(&call.event))?;
    }
    for entry in &attribution.anonymous {
        if !used_anonymous.contains(&entry.n) {
            return Err(format!("anonymous entry {} is not used", entry.n));
        }
    }
    let mut roster = Vec::new();
    for call in &attribution.speakers {
        if let Speaker::Entity { id } = call.speaker {
            if !roster.contains(&id) {
                roster.push(id);
            }
        }
    }
    if attribution.roster != roster {
        return Err("roster is not the distinct entity ids in first-appearance order".to_owned());
    }
    let book = ws.tree().map_err(|e| format!("{e:#}"))?;
    for (at, event) in part_value.events.iter().enumerate() {
        let Some(call) = attribution
            .speakers
            .iter()
            .find(|call| call.event == event.id)
        else {
            continue;
        };
        if !matches!(event.kind, EventType::Dialogue | EventType::Thought)
            || !matches!(call.speaker, Speaker::Unnumbered { .. })
        {
            continue;
        }
        let mut texts = vec![event.text.as_str()];
        if let Some(previous) = part_value.events[..at]
            .iter()
            .rev()
            .find(|previous| previous.kind == EventType::Narration)
        {
            texts.push(previous.text.as_str());
        }
        for entity in &snapshot.entities {
            for name in &entity.names {
                if !matches!(
                    name.kind,
                    crate::bible::NameKind::Title | crate::bible::NameKind::Description
                ) || !active_name(&book, part.chapter, name)
                {
                    continue;
                }
                let needle = chain.normalize(&name.text).map_err(|e| format!("{e:#}"))?;
                for text in &texts {
                    let normalized = chain.normalize(text).map_err(|e| format!("{e:#}"))?;
                    if whole_word(&normalized, &needle) {
                        return Err(
                            "A figure named by a fixed label is an entity, not anonymous."
                                .to_owned(),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn check_staged(ws: &Workspace, unit: &Unit, value: &Value, _pool: &Chain) -> Result<(), String> {
    let Unit::Part { id: part } = *unit else {
        return Err("StagedPart runs on a part".to_owned());
    };
    let staged: StagedPart =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a StagedPart: {e}"))?;
    if staged.part != part {
        return Err(format!(
            "StagedPart names part {}, not {}",
            staged.part, part
        ));
    }
    let part_value = prepared(ws, unit)?;
    let attribution: Attribution = serde_json::from_value(current_json(ws, "Attribution", unit)?)
        .map_err(|e| format!("not an Attribution: {e}"))?;
    let positions: HashMap<EventId, usize> = part_value
        .events
        .iter()
        .enumerate()
        .map(|(at, event)| (event.id, at))
        .collect();
    let speakers: HashMap<EventId, Speaker> = attribution
        .speakers
        .iter()
        .map(|call| (call.event, call.speaker))
        .collect();
    let mut seen: HashMap<EventId, u32> = HashMap::new();
    let mut last_line_end: Option<usize> = None;
    for line in &staged.lines {
        if line.sources.is_empty() {
            return Err(format!("line {} has no sources", line.id));
        }
        let mut previous = None;
        let mut text = String::new();
        for source in &line.sources {
            let Some(&position) = positions.get(source) else {
                return Err(format!("line {} names unknown event {}", line.id, source));
            };
            if let Some(previous) = previous {
                if position != previous + 1 {
                    return Err(format!(
                        "line {} sources are not a consecutive run in part order",
                        line.id
                    ));
                }
            } else {
                if last_line_end.is_some_and(|end| position <= end) {
                    return Err("lines are not in part order".to_owned());
                }
            }
            previous = Some(position);
            *seen.entry(*source).or_default() += 1;
            let event = &part_value.events[position];
            text.push_str(&event.text);
            let Some(speaker) = speakers.get(source) else {
                return Err(format!("event {source} has no speaker in the attribution"));
            };
            if *speaker != line.speaker {
                return Err(format!(
                    "line {} has a speaker different from its sources",
                    line.id
                ));
            }
            if let Speaker::Unnumbered { n } = line.speaker {
                if !attribution.anonymous.iter().any(|entry| entry.n == n) {
                    return Err(format!("anonymous speaker {n} has no anonymous entry"));
                }
            }
            check_role(event, line.speaker, attribution.thoughts.contains(source))?;
        }
        if matches!(line.speaker, Speaker::Anonymous { .. }) {
            return Err(format!("line {} has an Anonymous speaker", line.id));
        }
        if line.id != line.sources[0] {
            return Err(format!(
                "line id {} is not its first source {}",
                line.id, line.sources[0]
            ));
        }
        if line.text != text {
            return Err(format!("line {} text differs from its sources", line.id));
        }
        last_line_end = previous;
        check_tokens(line)?;
    }
    for dropped in &staged.dropped {
        if !positions.contains_key(&dropped.event) {
            return Err(format!(
                "dropped event {} is not in this part",
                dropped.event
            ));
        }
        if dropped.reason.trim().is_empty() {
            return Err(format!("dropped event {} has no reason", dropped.event));
        }
        *seen.entry(dropped.event).or_default() += 1;
    }
    for event in &part_value.events {
        let count = seen.get(&event.id).copied().unwrap_or(0);
        if count != 1 {
            return Err(format!(
                "event {} appears {count} times, not once",
                event.id
            ));
        }
    }
    Ok(())
}

