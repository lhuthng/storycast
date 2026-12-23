//! The locked checks on accepted artifacts that this slice adds (spec §6).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::bible::{active_name, Bible};
use crate::chain::Chain;
use crate::contracts::{
    Attribution, Cast, Cue, Event, EventType, Line, PreparedPart, Script, SoundCues, StagedPart,
    Take, TakeSpec,
};
use crate::ids::{EventId, LineId, Speaker, Unit};
use crate::steps::StepId;
use crate::workspace::Workspace;

/// Checks the invariants of `step`'s contract on `unit`.
pub(crate) fn check(
    ws: &Workspace,
    step: StepId,
    unit: &Unit,
    value: &Value,
    chain: &Chain,
    input: &Value,
) -> Result<(), String> {
    match step {
        StepId::DigestAttribution => check_attribution(ws, unit, value, chain),
        StepId::DigestStaging => check_staged(ws, unit, value, chain),
        StepId::DigestSound => check_sound_cues(unit, value, chain, input),
        StepId::DigestAssemble => check_script(ws, unit, value, input, chain),
        StepId::RenderCast => check_cast(ws, unit, value, chain, input),
        StepId::RenderLines => check_take_spec(ws, unit, value, chain, input),
        StepId::RenderSpeak => check_take(ws, unit, value, chain, input),
        StepId::MergeMix => crate::mix::check_audio(ws, unit, value, chain, input),
        _ => Ok(()),
    }
}

fn current_json(ws: &Workspace, contract: &str, unit: &Unit) -> Result<Value, String> {
    let record = ws
        .ledger()
        .current(contract, unit)
        .ok_or_else(|| format!("no {contract} for {unit}"))?;
    ws.store()
        .get_json(&record.hash)
        .map_err(|e| format!("{e:#}"))
}

fn prepared(ws: &Workspace, unit: &Unit) -> Result<PreparedPart, String> {
    serde_json::from_value(current_json(ws, "PreparedPart", unit)?)
        .map_err(|e| format!("not a PreparedPart: {e}"))
}

fn snapshot(ws: &Workspace, chapter: crate::ids::ChapterId) -> Result<Bible, String> {
    let book = ws.tree().map_err(|e| format!("{e:#}"))?;
    let bible = crate::bible::current(ws).map_err(|e| format!("{e:#}"))?;
    Ok(bible.as_of(&book, Some(chapter)))
}

fn whole_word(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    haystack.match_indices(needle).any(|(at, _)| {
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

fn check_attribution(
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

fn check_staged(ws: &Workspace, unit: &Unit, value: &Value, _pool: &Chain) -> Result<(), String> {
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

fn check_role(event: &Event, speaker: Speaker, is_thought: bool) -> Result<(), String> {
    let source = event.id;
    if is_thought && matches!(speaker, Speaker::Narrator) {
        return Err(format!("dialogue or thought event {source} is Narrator"));
    }
    match event.kind {
        EventType::Narration if !is_thought && !matches!(speaker, Speaker::Narrator) => {
            Err(format!("narration event {source} is not Narrator"))
        }
        EventType::Dialogue | EventType::Thought if matches!(speaker, Speaker::Narrator) => {
            Err(format!("dialogue or thought event {source} is Narrator"))
        }
        _ => Ok(()),
    }
}

fn check_tokens(line: &Line) -> Result<(), String> {
    let chars: Vec<char> = line.text.chars().collect();
    for token in &line.tokens {
        if token.class.trim().is_empty() || token.reason.trim().is_empty() {
            return Err(format!(
                "line {} has a token without class or reason",
                line.id
            ));
        }
        if token.start >= token.end || token.end > chars.len() {
            return Err(format!("line {} has a token span out of range", line.id));
        }
        let phrase: String = chars[token.start..token.end].iter().collect();
        if phrase != token.phrase {
            return Err(format!(
                "line {} token phrase {:?} is not at {}..{}",
                line.id, token.phrase, token.start, token.end
            ));
        }
    }
    for (at, token) in line.tokens.iter().enumerate() {
        for other in &line.tokens[at + 1..] {
            if token.start < other.end && other.start < token.end {
                return Err(format!("line {} has overlapping tokens", line.id));
            }
        }
    }
    Ok(())
}

fn check_cues(chain: &Chain, cues: &[Cue], lines: &BTreeSet<LineId>) -> Result<(), String> {
    for (at, cue) in cues.iter().enumerate() {
        if let Some(why) = chain.sounds().cue_problem(cue, Some(lines)) {
            return Err(format!("cue {} {why}", at + 1));
        }
    }
    Ok(())
}

fn check_sound_cues(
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
    let lines: BTreeSet<LineId> = parts
        .iter()
        .flat_map(|part| part.lines.iter().map(|line| line.id))
        .collect();
    check_cues(chain, &cues.cues, &lines)
}

fn check_cast(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    chain: &Chain,
    input: &Value,
) -> Result<(), String> {
    if !matches!(unit, Unit::Book) {
        return Err("Cast runs on the book".to_owned());
    }
    let cast: Cast =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a Cast: {e}"))?;
    let Some(engine) = chain.engine() else {
        return Err("Cast needs an engine".to_owned());
    };
    let mut entities = HashSet::new();
    if let Some(bible) = input.get("Bible") {
        let known: HashSet<String> = bible
            .get("entities")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if !known.is_empty() {
            for entry in &cast.entries {
                if !known.contains(&entry.entity.to_string()) {
                    return Err(format!("entry for unknown entity {}", entry.entity));
                }
            }
        }
    }
    if cast.engine != engine.name {
        return Err(format!(
            "Cast names engine {:?}, not {:?}",
            cast.engine, engine.name
        ));
    }
    let target = ws
        .settings()
        .get("language.target")
        .and_then(Value::as_str)
        .unwrap_or("");
    let narrator = cast
        .slots
        .iter()
        .find(|slot| slot.profile == "Narrator")
        .map(|slot| slot.voice.as_str());
    for entry in &cast.entries {
        if !entities.insert(entry.entity) {
            return Err(format!("two entries for entity {}", entry.entity));
        }
        let voice = engine
            .voice(&entry.voice)
            .ok_or_else(|| format!("entry names unknown voice {:?}", entry.voice))?;
        if !crate::engine::speaks(voice, target) {
            return Err(format!(
                "entry voice {:?} does not speak {target:?}",
                entry.voice
            ));
        }
    }
    let mut slots = HashSet::new();
    let mut combo: HashMap<String, Vec<&str>> = HashMap::new();
    for slot in &cast.slots {
        if slot.profile.trim().is_empty() {
            return Err("a slot has an empty profile".to_owned());
        }
        if slot.n == 0 {
            return Err("a slot number starts at 1".to_owned());
        }
        if !slots.insert((slot.profile.clone(), slot.n)) {
            return Err(format!("two slots for {} {}", slot.profile, slot.n));
        }
        let voice = engine
            .voice(&slot.voice)
            .ok_or_else(|| format!("slot names unknown voice {:?}", slot.voice))?;
        if !crate::engine::speaks(voice, target) {
            return Err(format!(
                "slot voice {:?} does not speak {target:?}",
                slot.voice
            ));
        }
        if slot.profile == "Narrator" {
            if slot.n != 1 {
                return Err(format!("reserved slot {} has n = 1", slot.profile));
            }
            continue;
        }
        if slot.profile == "anonymous" {
            continue;
        }
        if !chain
            .profiles()
            .iter()
            .any(|profile| profile == &slot.profile)
        {
            return Err(format!(
                "slot profile {:?} is not declared by the adapter",
                slot.profile
            ));
        }
        let required = crate::engine::profile_tags(&slot.profile);
        if !required.iter().all(|tag| voice.tags.contains(tag))
            && Some(slot.voice.as_str()) != narrator
            && !engine.fits(target, &slot.profile, &[]).is_empty()
        {
            return Err(format!(
                "slot voice {:?} does not fit profile {:?}",
                slot.voice, slot.profile
            ));
        }
        combo
            .entry(slot.profile.clone())
            .or_default()
            .push(slot.voice.as_str());
    }
    for (profile, voices) in combo {
        let unique: HashSet<&str> = voices.iter().copied().collect();
        if unique.len() != voices.len() {
            return Err(format!("combo slots of profile {profile:?} share a voice"));
        }
    }
    Ok(())
}

fn check_take_spec(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    chain: &Chain,
    input: &Value,
) -> Result<(), String> {
    let Unit::Take {
        id: id @ (crate::ids::TakeId::Title { .. } | crate::ids::TakeId::Line { .. }),
    } = *unit
    else {
        return Err("TakeSpec runs on a speech take".to_owned());
    };
    let spec: TakeSpec =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a TakeSpec: {e}"))?;
    if spec.id != id {
        return Err(format!("TakeSpec names take {}, not {id}", spec.id));
    }
    if spec.text.trim().is_empty() {
        return Err("TakeSpec text is not empty".to_owned());
    }
    if spec.voice.trim().is_empty() {
        return Err("TakeSpec voice is not empty".to_owned());
    }
    let cast: Cast = serde_json::from_value(input.get("Cast").cloned().unwrap_or(Value::Null))
        .map_err(|e| format!("not a Cast: {e}"))?;
    let cast_voice = |pred: &dyn Fn(&str, &str) -> bool| -> bool {
        cast.slots
            .iter()
            .any(|slot| pred(&slot.profile, &slot.voice) && slot.voice == spec.voice)
    };
    match spec.speaker {
        Speaker::Entity { id } => {
            let entry = cast.entries.iter().find(|entry| entry.entity == id);
            if entry.map(|entry| entry.voice.as_str()) != Some(spec.voice.as_str()) {
                return Err(format!("TakeSpec voice is not the cast's voice for {id}"));
            }
        }
        Speaker::Narrator => {
            if !cast_voice(&|profile, _| profile == "Narrator") {
                return Err("TakeSpec voice is not the cast's Narrator voice".to_owned());
            }
        }
        Speaker::Anonymous { .. } | Speaker::Unnumbered { .. } => {
            if !cast.slots.iter().any(|slot| slot.voice == spec.voice) {
                return Err("TakeSpec voice is not one of the cast's slot voices".to_owned());
            }
        }
    }
    let Some(engine) = chain.engine() else {
        return Err("TakeSpec needs an engine".to_owned());
    };
    let voice = engine
        .voice(&spec.voice)
        .ok_or_else(|| format!("TakeSpec names unknown voice {:?}", spec.voice))?;
    let target = ws
        .settings()
        .get("language.target")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !crate::engine::speaks(voice, target) {
        return Err(format!(
            "voice {:?} does not speak the target language {target:?}",
            spec.voice
        ));
    }
    if spec
        .controls
        .get("moods")
        .and_then(Value::as_array)
        .is_none()
    {
        return Err("TakeSpec.controls has a moods list".to_owned());
    }
    let moods = |value: &Value| -> Result<Vec<String>, String> {
        serde_json::from_value(value.clone()).map_err(|e| format!("not a list of moods: {e}"))
    };
    let salt = |chapter: crate::ids::ChapterId, line: crate::ids::LineId| -> u32 {
        ws.settings()
            .get("takes.salts")
            .and_then(Value::as_object)
            .and_then(|salts| salts.get(&format!("{chapter}:{}", line.n)))
            .and_then(Value::as_u64)
            .map_or(0, |n| n.min(u32::MAX as u64) as u32)
    };
    match id {
        crate::ids::TakeId::Title { .. } => {
            if spec.speaker != Speaker::Narrator {
                return Err("the title take is spoken by the Narrator".to_owned());
            }
            let title = input.get("title").and_then(Value::as_str).unwrap_or("");
            if spec.text != title {
                return Err("the title take does not say the chapter title".to_owned());
            }
            if !spec.tokens.is_empty() || !moods(&spec.controls["moods"])?.is_empty() {
                return Err("the title take has no tokens or moods".to_owned());
            }
            if spec.salt != 0 {
                return Err("the title take has salt 0".to_owned());
            }
        }
        crate::ids::TakeId::Line { chapter, line } => {
            let script: Script =
                serde_json::from_value(input.get("Script").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("not a Script: {e}"))?;
            let found = script
                .lines
                .iter()
                .find(|item| item.id == line)
                .ok_or_else(|| format!("TakeSpec names unknown line {line}"))?;
            if spec.speaker != found.speaker {
                return Err(format!("TakeSpec for line {line} has another speaker"));
            }
            if spec.text != found.text {
                return Err(format!("TakeSpec for line {line} has another text"));
            }
            if spec.tokens != found.tokens {
                return Err(format!("TakeSpec for line {line} has other tokens"));
            }
            if moods(&spec.controls["moods"])? != found.mood {
                return Err(format!("TakeSpec for line {line} has other moods"));
            }
            if spec.salt != salt(chapter, line) {
                return Err(format!("TakeSpec for line {line} has another salt"));
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn check_take(
    ws: &Workspace,
    unit: &Unit,
    value: &Value,
    chain: &Chain,
    input: &Value,
) -> Result<(), String> {
    let Unit::Take { id } = *unit else {
        return Err("Take runs on a take".to_owned());
    };
    let take: Take =
        serde_json::from_value(value.clone()).map_err(|e| format!("not a Take: {e}"))?;
    if take.id != id {
        return Err(format!("Take names take {}, not {id}", take.id));
    }
    let spec: TakeSpec =
        serde_json::from_value(input.clone()).map_err(|e| format!("not a TakeSpec: {e}"))?;
    if spec.id != id {
        return Err(format!("the TakeSpec names take {}, not {id}", spec.id));
    }
    if take.format.trim().is_empty() {
        return Err("Take has an empty format".to_owned());
    }
    if !take.duration.is_finite() || take.duration <= 0.0 {
        return Err("Take has a duration above 0".to_owned());
    }
    let Some(engine) = chain.engine() else {
        return Err("Take needs an engine".to_owned());
    };
    if !engine.describe.format.is_empty() && take.format != engine.describe.format {
        return Err(format!(
            "Take format {:?} is not the engine's format",
            take.format
        ));
    }
    match take.audio.kind {
        crate::store::BlobKind::Audio => {}
        _ => return Err("Take.audio is not an audio blob".to_owned()),
    }
    match ws
        .store()
        .get(crate::store::BlobKind::Audio, &take.audio.hash)
    {
        Ok(bytes) if !bytes.is_empty() => {}
        Ok(_) => return Err("Take.audio is an empty audio blob".to_owned()),
        Err(_) => return Err("Take.audio is not in the store".to_owned()),
    }
    let chars = spec.text.chars().count().max(1) as f64;
    let rate = engine.describe.chars_per_second;
    let low = chars / rate.max.max(1.0) * 0.9;
    let high = chars / rate.min.max(1.0) * 1.1;
    if take.duration < low || take.duration > high {
        return Err(format!(
            "Take duration {:.3}s is outside {low:.3}..={high:.3}s for {chars:.0} characters",
            take.duration
        ));
    }
    Ok(())
}

fn check_script(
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
    for line in &script.lines {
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
        if line.text != text {
            return Err(format!("line {} text differs from its sources", line.id));
        }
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
    let lines: BTreeSet<LineId> = script.lines.iter().map(|line| line.id).collect();
    check_cues(chain, &script.cues, &lines)?;
    Ok(())
}
