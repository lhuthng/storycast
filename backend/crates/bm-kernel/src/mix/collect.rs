use super::*;

fn announce_title(settings: &Settings) -> bool {
    settings
        .get("book.announce_title")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The chapter's script and takes in playback and cue order, with their records.
pub(crate) struct Collected {
    pub script: Value,
    pub takes: Vec<Value>,
    pub sound_takes: Vec<Value>,
    pub records: Vec<ArtifactRecord>,
}

/// Collects the chapter's script and every take it needs; `None` until all are stored.
pub(crate) fn collect(ws: &Workspace, chapter: ChapterId) -> Result<Option<Collected>, String> {
    let Some(script_record) = ws
        .ledger()
        .current("Script", &Unit::Chapter { id: chapter })
    else {
        return Ok(None);
    };
    let script_value: Value = ws
        .store()
        .get_json(&script_record.hash)
        .map_err(|e| format!("{e:#}"))?;
    let script: Script =
        serde_json::from_value(script_value.clone()).map_err(|e| format!("not a Script: {e}"))?;
    if script.chapter != chapter {
        return Err(format!(
            "Script names chapter {}, not {chapter}",
            script.chapter
        ));
    }
    let mut take_ids = Vec::new();
    if announce_title(ws.settings()) {
        take_ids.push(TakeId::Title { chapter });
    }
    for line in &script.lines {
        take_ids.push(TakeId::Line {
            chapter,
            line: line.id,
        });
    }
    let mut records = vec![script_record.clone()];
    let mut takes = Vec::with_capacity(take_ids.len());
    for id in &take_ids {
        let unit = Unit::Take { id: *id };
        let Some(record) = ws.ledger().current("Take", &unit) else {
            return Ok(None);
        };
        let value: Value = ws
            .store()
            .get_json(&record.hash)
            .map_err(|e| format!("{e:#}"))?;
        records.push(record.clone());
        takes.push(value);
    }
    let mut sound_takes = Vec::with_capacity(script.cues.len());
    for cue in 1..=script.cues.len() {
        let unit = crate::sounds::take_unit(chapter, cue as u32);
        let Some(record) = ws.ledger().current("SoundTake", &unit) else {
            return Ok(None);
        };
        let value: Value = ws
            .store()
            .get_json(&record.hash)
            .map_err(|e| format!("{e:#}"))?;
        records.push(record.clone());
        sound_takes.push(value);
    }
    Ok(Some(Collected {
        script: script_value,
        takes,
        sound_takes,
        records,
    }))
}
