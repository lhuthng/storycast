use super::*;

use std::sync::{Arc, Mutex};

use crate::contracts::{
    Anchor, Cue, CueKind, Event, EventType, Line, PreparedPart, SoundCues, SoundTake,
};
use crate::ids::{ChapterId, EventId, PartId, Speaker};
use crate::keys::sha256;
use crate::testkit::{unit, Answer, Rig, Server, SERVER_ANSWER};

const VOCAB: &str = r#"return {
  anonymous = { "woman+young", "man+adult" },
  normalize = function(text) return string.lower(text) end,
}"#;

pub(super) fn replying(content: &str) -> Answer {
    let body = SERVER_ANSWER.replace("__CONTENT__", &serde_json::to_string(content).unwrap());
    Answer {
        path: "/v1/chat/completions",
        status: 200,
        headers: Vec::new(),
        body: body.into_bytes(),
    }
}

pub(super) fn with_sound(rig: &Rig, server: &Server, packs: &[&str]) {
    rig.provider_at(&format!("{}/v1", server.base));
    rig.adapter_vocab("en", VOCAB);
    rig.setting("language.target", json!("en"));
    if !packs.is_empty() {
        rig.setting("sound.packs", json!(packs));
    }
    rig.core();
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.secrets_mut().set("openrouter", "sk-test").unwrap();
}

pub(super) type ClipSpec = (&'static str, f64, Option<&'static str>);
pub(super) type EntrySpec = (
    &'static str,
    CueKind,
    &'static [&'static str],
    &'static [&'static str],
    &'static [ClipSpec],
);
pub(super) type Seen = Arc<Mutex<Vec<(String, String)>>>;

pub(super) fn lua_list(items: &[&str]) -> String {
    items
        .iter()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Ships a pack with `assets/sounds.lua` and one clip per file.
pub(super) fn ship_pool(rig: &Rig, name: &str, entries: &[EntrySpec]) {
    let mut lua = String::from("return {\n");
    let mut files: Vec<(String, String)> = Vec::new();
    for &(id, kind, tags, negative, clips) in entries {
        lua.push_str(&format!(
            "  {{ id = {id:?}, mode = {:?}, tags = {{{}}}, negative_tags = {{{}}}, files = {{\n",
            sounds::cue_kind_name(kind),
            lua_list(tags),
            lua_list(negative)
        ));
        for &(bytes, duration, format) in clips {
            let hash = sha256(bytes.as_bytes());
            let hash_text = format!("{:?}", hash.to_string());
            match format {
                Some(fmt) => lua.push_str(&format!(
                    "    {{ hash = {hash_text}, duration = {duration}, format = {fmt:?} }},\n"
                )),
                None => lua.push_str(&format!(
                    "    {{ hash = {hash_text}, duration = {duration} }},\n"
                )),
            }
            files.push((format!("assets/files/{hash}"), bytes.to_owned()));
        }
        lua.push_str("  } },\n");
    }
    lua.push_str("}\n");
    files.push(("assets/sounds.lua".to_owned(), lua));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    rig.pack(name, &refs);
}

pub(super) fn event(chapter: ChapterId, n: u32) -> EventId {
    EventId { chapter, n }
}

pub(super) fn cue(anchor: Anchor, kind: CueKind, tags: &[&str], negative: &[&str]) -> Cue {
    Cue {
        anchor,
        kind,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        negative_tags: negative.iter().map(|t| (*t).to_owned()).collect(),
        hold: None,
        level: None,
    }
}

pub(super) fn line(id: EventId, speaker: Speaker, text: &str) -> Line {
    Line {
        id,
        sources: vec![id],
        speaker,
        text: text.to_owned(),
        mood: Vec::new(),
        tokens: Vec::new(),
    }
}

/// One part whose events are narration lines, seeded as prepared and staged.
pub(super) fn seed_part(
    rig: &Rig,
    chapter: ChapterId,
    index: u16,
    lines: Vec<Line>,
) -> (crate::keys::Key, crate::keys::Key) {
    let id = PartId { chapter, index };
    let events: Vec<Event> = lines
        .iter()
        .map(|l| Event {
            id: l.id,
            kind: EventType::Narration,
            text: l.text.clone(),
        })
        .collect();
    let prepared = PreparedPart {
        id,
        start: 0,
        end: lines.iter().map(|l| l.text.len()).sum(),
        events,
    };
    let staged = StagedPart {
        part: id,
        lines,
        dropped: Vec::new(),
    };
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let at = Unit::Part { id };
    let kp = crate::keys::Key::from(ws.seed(StepId::DigestPrepare, &at, &prepared).unwrap().hash);
    let ks = crate::keys::Key::from(ws.seed(StepId::DigestStaging, &at, &staged).unwrap().hash);
    (kp, ks)
}

pub(super) fn seed_cues(rig: &Rig, chapter: ChapterId, cues: Vec<Cue>) -> crate::keys::Key {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    crate::keys::Key::from(
        ws.seed(
            StepId::DigestSound,
            &unit(chapter),
            &SoundCues { chapter, cues },
        )
        .unwrap()
        .hash,
    )
}

pub(super) fn capture_server(answer: Value) -> (Server, Seen) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let server = Server::responding(move |_, request| {
        let system = request["messages"][0]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let user = request["messages"][1]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        log.lock().unwrap().push((system.clone(), user));
        let content = if system.contains("sound cues") {
            answer.to_string()
        } else {
            json!({}).to_string()
        };
        vec![replying(&content)]
    });
    (server, seen)
}

pub(super) fn take_of(
    ws: &Workspace,
    chapter: ChapterId,
    cue: u32,
) -> (SoundTake, crate::ledger::ArtifactRecord) {
    let unit = sounds::take_unit(chapter, cue);
    let record = ws
        .ledger()
        .latest("SoundTake", &unit, Some(StepId::RenderSound))
        .unwrap()
        .clone();
    let take: SoundTake = ws.store().get_json(&record.hash).unwrap();
    (take, record)
}

pub(super) fn forest_pool(rig: &Rig) {
    ship_pool(
        rig,
        "sound",
        &[
            (
                "forest",
                CueKind::Bed,
                &["forest", "day"],
                &["night"],
                &[("forest-audio", 12.5, None)],
            ),
            (
                "calm",
                CueKind::Music,
                &["calm", "night"],
                &[],
                &[("calm-audio", 30.0, None)],
            ),
            (
                "sword",
                CueKind::Hit,
                &["sword", "battle"],
                &[],
                &[("sword-audio", 0.8, None)],
            ),
        ],
    );
}
