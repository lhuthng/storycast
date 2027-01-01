use super::*;

pub(super) fn check_cast(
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

fn balanced_outer_inner(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    for (open, close) in [
        ('"', '"'),
        ('\'', '\''),
        ('“', '”'),
        ('‘', '’'),
        ('「', '」'),
        ('『', '』'),
    ] {
        let open_len = open.len_utf8();
        let close_len = close.len_utf8();
        if trimmed.len() > open_len + close_len
            && trimmed.starts_with(open)
            && trimmed.ends_with(close)
        {
            let inner = &trimmed[open_len..trimmed.len() - close_len];
            if !inner.trim().is_empty() {
                return Some(inner);
            }
        }
    }
    None
}

fn normalized_take_text(text: &str) -> String {
    let mut current = text.trim().to_string();
    while let Some(inner) = balanced_outer_inner(&current) {
        current = inner.trim().to_string();
    }
    current
        .trim()
        .trim_start_matches(['.', '!', '?', ',', ':', ';'])
        .trim()
        .to_string()
}

pub(super) fn check_take_spec(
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
            if spec.text != title && spec.text != normalized_take_text(title) {
                return Err("the title take does not say the chapter title".to_owned());
            }
            if !spec.tokens.is_empty() || !moods(&spec.controls["moods"])?.is_empty() {
                return Err("the title take has no tokens or moods".to_owned());
            }
            if !spec.marks.is_empty() {
                return Err("the title take has no marks".to_owned());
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
            if spec.text != found.text && spec.text != normalized_take_text(&found.text) {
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
            let chars = spec.text.chars().count();
            let mut want: Vec<TakeMark> = script
                .cues
                .iter()
                .enumerate()
                .filter_map(|(at, cue)| match cue.anchor {
                    Anchor::Line {
                        line: anchor_line,
                        pos: LinePos::Offset(offset),
                    } if anchor_line == line && offset > 0 && offset < chars => Some(TakeMark {
                        cue: at as u32 + 1,
                        offset,
                    }),
                    _ => None,
                })
                .collect();
            want.sort_by_key(|mark| (mark.offset, mark.cue));
            if spec.marks != want {
                return Err(format!("TakeSpec for line {line} has other marks"));
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

pub(super) fn check_take(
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
    let seg_cfg =
        bm_protocol::SegmentAudioConfig::from_settings_value(ws.settings().get("speak.audio"))
            .map_err(|e| format!("bad speak.audio settings: {e:#}"))?;
    let expected_format = if seg_cfg.needs_transcode() {
        seg_cfg.format.ext()
    } else {
        engine.describe.format.as_str()
    };
    if !expected_format.is_empty() && take.format != expected_format {
        return Err(format!(
            "Take format {:?} is not the expected format {expected_format:?}",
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
    let want: BTreeSet<u32> = spec.marks.iter().map(|mark| mark.cue).collect();
    let got: BTreeSet<u32> = take.marks.keys().copied().collect();
    if want != got {
        return Err("Take marks do not match the TakeSpec's marks".to_owned());
    }
    for (cue, at) in &take.marks {
        if !at.is_finite() || *at < 0.0 || *at > take.duration + 1e-6 {
            return Err(format!("Take mark {cue} is not a time inside the take"));
        }
    }
    Ok(())
}

