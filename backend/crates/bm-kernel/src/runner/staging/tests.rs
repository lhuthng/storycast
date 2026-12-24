use super::*;
use crate::bible::{
    Bible, BibleChange, EntityChange, EntityKind, NameChange, NameKind, ProgressChange,
};
use crate::chain::Chain;
use crate::contracts::{
    Attribution, Dropped, EditBy, Event, EventType, Judgment, PreparedPart, SpeakerCall,
    StagedPart, Token,
};
use crate::failure::FailureKind;
use crate::ids::{ChapterId, EntityId, EventId, PartId, Speaker, Unit};
use crate::ledger::{LogKind, Status};
use crate::lua::{Context as LuaContext, Said};
use crate::ops::{apply, Op};
use crate::runner::schedule;
use crate::runner::{Outcome, Runner};
use crate::script::Prompt;
use crate::steps::{Hook, Scope, StepId};
use crate::testkit::{unit, Answer, Rig, Server, SERVER_ANSWER};
use crate::workspace::Workspace;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const VOCAB: &str = r#"return {
  anonymous = { "woman+young", "man+adult" },
  normalize = function(text) return string.lower(text) end,
}"#;

const REPAIR_TEST: &str = r#"
return {
  point = "digest.repair",
  prompt = { { name = "how", order = 10, text = "Proofread the text." } },
  post = function(ctx, raw) return { text = raw.text, edits = raw.edits or {} } end,
  gate = function(ctx, output) return { action = "next" } end,
}
"#;

const JUDGE_ACCEPT: &str = r#"
return {
  point = "digest.judge",
  prompt = { { name = "how", order = 10, text = "Judge the first text." } },
  post = function(ctx, raw) return { accepted = raw.accepted, findings = raw.findings or {} } end,
  gate = function(ctx, output)
    if not output.accepted then
      return { action = "jump", to = "digest.repair", scope = "chapter",
               code = "rejected_part",
               feedback = "The judge rejected the part. Keep the meaning of the source.",
               why = "the judge rejected the part" }
    end
    return { action = "next" }
  end,
}
"#;

const JUDGE_JUMP: &str = r#"
return {
  point = "digest.judge",
  prompt = { { name = "how", order = 10, text = "Judge the second text." } },
  post = function(ctx, raw) return { accepted = raw.accepted, findings = raw.findings or {} } end,
  gate = function(ctx, output)
    if not output.accepted then
      return { action = "jump", to = "digest.repair", scope = "chapter",
               code = "rejected_part",
               feedback = "The judge rejected the part. Keep the meaning of the source.",
               why = "the judge rejected the part" }
    end
    return { action = "next" }
  end,
}
"#;

fn replying(content: &str) -> Answer {
    let body = SERVER_ANSWER.replace("__CONTENT__", &serde_json::to_string(content).unwrap());
    Answer {
        path: "/v1/chat/completions",
        status: 200,
        headers: Vec::new(),
        body: body.into_bytes(),
    }
}

fn with_provider(rig: &Rig, server: &Server, core: bool) {
    rig.provider_at(&format!("{}/v1", server.base));
    rig.adapter_vocab("vi", VOCAB);
    rig.setting("language.target", json!("vi"));
    if core {
        rig.core();
    }
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.secrets_mut().set("openrouter", "sk-test").unwrap();
}

fn seed_part(rig: &Rig, chapter: ChapterId, index: u16, first: u32, events: &[(&str, EventType)]) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let mut at = 0usize;
    let events: Vec<Event> = events
        .iter()
        .enumerate()
        .map(|(n, (text, kind))| {
            at += text.len();
            Event {
                id: EventId {
                    chapter,
                    n: first + n as u32,
                },
                kind: *kind,
                text: (*text).to_owned(),
            }
        })
        .collect();
    let id = PartId { chapter, index };
    ws.seed(
        StepId::DigestPrepare,
        &Unit::Part { id },
        &PreparedPart {
            id,
            start: 0,
            end: at,
            events,
        },
    )
    .unwrap();
}

fn change(chapter: ChapterId, entities: Vec<EntityChange>) -> BibleChange {
    BibleChange {
        chapter,
        entities,
        glossary: Vec::new(),
        progress: Some(ProgressChange {
            summary: "Something happens.".to_owned(),
            present: Vec::new(),
            place: None,
        }),
        mentions: Vec::new(),
    }
}

fn entity(id: u64, name: &str) -> EntityChange {
    EntityChange {
        id: EntityId(id),
        kind: EntityKind::Character,
        names: vec![NameChange {
            text: name.to_owned(),
            kind: NameKind::Real,
        }],
        state: Vec::new(),
        hints: Vec::new(),
        by: EditBy::Model,
    }
}

fn add_change(rig: &Rig, change: &BibleChange) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::DigestBible, &unit(change.chapter), change)
        .unwrap();
    crate::bible::absorb(&mut ws, change).unwrap();
}

fn part(chapter: ChapterId, index: u16) -> Unit {
    Unit::Part {
        id: PartId { chapter, index },
    }
}

fn part_id(chapter: ChapterId, index: u16) -> PartId {
    PartId { chapter, index }
}

fn event(chapter: ChapterId, n: u32) -> EventId {
    EventId { chapter, n }
}

fn attribution(
    id: PartId,
    calls: Vec<(EventId, Speaker)>,
    anonymous: Vec<(u32, &str)>,
    roster: Vec<EntityId>,
    thoughts: Vec<EventId>,
) -> Attribution {
    Attribution {
        part: id,
        speakers: calls
            .into_iter()
            .map(|(event, speaker)| SpeakerCall { event, speaker })
            .collect(),
        roster,
        anonymous: anonymous
            .into_iter()
            .map(|(n, profile)| crate::contracts::Anonymous {
                n,
                profile: profile.to_owned(),
            })
            .collect(),
        thoughts,
    }
}

fn seed_attribution(rig: &Rig, unit: &Unit, value: &Attribution) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::DigestAttribution, unit, value).unwrap();
}

fn message_of(request: &Value) -> (String, String) {
    (
        request["messages"][0]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned(),
        request["messages"][1]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned(),
    )
}

#[test]
fn staging_builds_lines_with_their_speakers_and_unchanged_text() {
    let rig = Rig::new();
    let chapter = ChapterId::from_url("https://e.com/1");
    let id = part_id(chapter, 1);
    let answer = json!({
        "lines": [
            {
                "sources": [event(chapter, 1).to_string(), event(chapter, 2).to_string()],
                "mood": ["calm"],
                "tokens": [
                    { "class": "sfx", "phrase": "door", "start": 4, "end": 8, "reason": "a door sounds" }
                ],
            },
            { "sources": [event(chapter, 3).to_string()] },
            { "sources": [event(chapter, 4).to_string()] },
        ],
        "dropped": [{ "event": event(chapter, 5).to_string(), "reason": "background" }],
    });
    let server = Server::responding(move |_, request| {
        let (system, _) = message_of(request);
        assert!(
            system.contains("Group consecutive events into lines by speaker."),
            "{system}"
        );
        vec![replying(&answer.to_string())]
    });
    with_provider(&rig, &server, true);
    let chapter = rig.chapter("https://e.com/1", "One", "The door opens. Mai Lan enters.");
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[
            ("The door opens.", EventType::Narration),
            ("Mai Lan enters.", EventType::Narration),
            ("Hello.", EventType::Dialogue),
            ("How are you?", EventType::Dialogue),
            ("The wind blows.", EventType::Narration),
        ],
    );
    seed_attribution(
        &rig,
        &part(chapter, 1),
        &attribution(
            id,
            vec![
                (event(chapter, 1), Speaker::Narrator),
                (event(chapter, 2), Speaker::Narrator),
                (event(chapter, 3), Speaker::Entity { id: EntityId(1) }),
                (event(chapter, 4), Speaker::Unnumbered { n: 1 }),
                (event(chapter, 5), Speaker::Narrator),
            ],
            vec![(1, "woman+young")],
            vec![EntityId(1)],
            Vec::new(),
        ),
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner
            .run(StepId::DigestStaging, &part(chapter, 1))
            .unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 1);
    let calls: Vec<(Unit, u16)> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Call {
                unit: at,
                step,
                part,
                ..
            } if *step == StepId::DigestStaging => Some((*at, *part)),
            _ => None,
        })
        .collect();
    assert_eq!(calls, [(part(chapter, 1), 0)]);
    let staged: StagedPart = ws
        .get(&part(chapter, 1), Some(StepId::DigestStaging))
        .unwrap()
        .unwrap();
    assert_eq!(staged.part, id);
    assert_eq!(staged.lines.len(), 3);
    assert_eq!(staged.lines[0].id, event(chapter, 1));
    assert_eq!(
        staged.lines[0].sources,
        [event(chapter, 1), event(chapter, 2)]
    );
    assert_eq!(staged.lines[0].speaker, Speaker::Narrator);
    assert_eq!(staged.lines[0].text, "The door opens.Mai Lan enters.");
    assert_eq!(staged.lines[0].mood, ["calm"]);
    assert_eq!(
        staged.lines[0].tokens,
        [Token {
            class: "sfx".to_owned(),
            phrase: "door".to_owned(),
            start: 4,
            end: 8,
            reason: "a door sounds".to_owned(),
        }]
    );
    assert_eq!(staged.lines[1].id, event(chapter, 3));
    assert_eq!(staged.lines[1].speaker, Speaker::Entity { id: EntityId(1) });
    assert_eq!(staged.lines[1].text, "Hello.");
    assert_eq!(staged.lines[2].id, event(chapter, 4));
    assert_eq!(staged.lines[2].speaker, Speaker::Unnumbered { n: 1 });
    assert_eq!(staged.lines[2].text, "How are you?");
    assert_eq!(
        staged.dropped,
        [Dropped {
            event: event(chapter, 5),
            reason: "background".to_owned(),
        }]
    );
}

#[test]
fn staging_jumps_to_attribution_for_the_same_part_only() {
    let rig = Rig::new();
    let chapter = ChapterId::from_url("https://e.com/1");
    let id1 = part_id(chapter, 1);
    let id2 = part_id(chapter, 2);
    let e1 = event(chapter, 1);
    let e2 = event(chapter, 2);
    let e3 = event(chapter, 3);
    let server = Server::responding(move |_, request| {
        let (system, user) = message_of(request);
        let content = if system.contains("Group consecutive events") {
            if user.contains(&format!("Part {chapter}#p2:")) {
                json!({
                    "lines": [{ "sources": [e3.to_string()] }],
                    "dropped": [],
                })
            } else {
                json!({
                    "lines": [{ "sources": [e1.to_string(), e2.to_string()] }],
                    "dropped": [],
                })
            }
        } else if user.contains(&format!("Part {chapter}#p2:")) {
            json!({
                "anonymous": [],
                "speakers": [{ "event": e3.to_string(), "as": "Narrator" }],
                "thoughts": [],
            })
        } else if user.contains("Feedback:") {
            json!({
                "anonymous": [],
                "speakers": [
                    { "event": e1.to_string(), "as": "E-1" },
                    { "event": e2.to_string(), "as": "E-1" },
                ],
                "thoughts": [],
            })
        } else {
            json!({
                "anonymous": [{ "key": "a", "profile": "woman+young" }],
                "speakers": [
                    { "event": e1.to_string(), "as": "E-1" },
                    { "event": e2.to_string(), "as": "anon:a" },
                ],
                "thoughts": [],
            })
        };
        vec![replying(&content.to_string())]
    });
    with_provider(&rig, &server, true);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello. Hi there. Mai Lan waits.");
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[
            ("Hello.", EventType::Dialogue),
            ("Hi there.", EventType::Dialogue),
        ],
    );
    seed_part(
        &rig,
        chapter,
        2,
        3,
        &[("Mai Lan waits.", EventType::Narration)],
    );
    add_change(&rig, &change(chapter, vec![entity(1, "Mai Lan")]));
    rig.function(
        "jump_to_attribution.lua",
        r#"return {
  point = "digest.staging",
  gate = function(ctx, output)
    local attr = (ctx.input or {}).Attribution or {}
    local spks = attr.speakers or {}
    if #spks >= 2 and spks[1].speaker.kind ~= spks[2].speaker.kind then
      return {
        action = "jump",
        to = "digest.attribution",
        scope = "part",
        code = "speaker_conflict",
        feedback = "Events have different speakers.",
        why = "test jump to attribution",
      }
    end
    return { action = "next" }
  end,
}
"#,
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner
            .run(StepId::DigestAttribution, &part(chapter, 1))
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(
        runner
            .run(StepId::DigestAttribution, &part(chapter, 2))
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(
        runner
            .run(StepId::DigestStaging, &part(chapter, 2))
            .unwrap(),
        Outcome::Next
    );
    drop(runner);
    let old_one = ws
        .ledger()
        .current("Attribution", &part(chapter, 1))
        .unwrap()
        .clone();
    let old_two = ws
        .ledger()
        .current("Attribution", &part(chapter, 2))
        .unwrap()
        .clone();
    let before_two: Attribution = ws
        .get(&part(chapter, 2), Some(StepId::DigestAttribution))
        .unwrap()
        .unwrap();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestStaging).unwrap();
    plan.jobs
        .retain(|job| matches!(job.step, StepId::DigestAttribution | StepId::DigestStaging));
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(server.hits(), 6);
    let events = ws.ledger().events();
    let jumps: Vec<(Unit, StepId, StepId, String)> = events
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Jump {
                unit: target,
                from,
                to,
                feedback,
            } => Some((*target, *from, *to, feedback.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(jumps.len(), 1);
    assert_eq!(jumps[0].0, part(chapter, 1));
    assert_eq!(jumps[0].1, StepId::DigestStaging);
    assert_eq!(jumps[0].2, StepId::DigestAttribution);
    let jump_at = events
        .iter()
        .position(|log| matches!(&log.kind, LogKind::Jump { .. }))
        .unwrap();
    let retried_user = events[jump_at + 1..]
        .iter()
        .find_map(|log| match &log.kind {
            LogKind::Call {
                unit: at,
                step,
                key,
                call,
                ..
            } if *at == part(chapter, 1)
                && *step == StepId::DigestAttribution
                && *key != old_one.key =>
            {
                let blob: Value = ws.store().get_json(call).unwrap();
                Some(blob["messages"][1]["content"].as_str().unwrap().to_owned())
            }
            _ => None,
        })
        .expect("the attribution call after the jump");
    assert!(
        retried_user.ends_with(&format!("Feedback:\n{}", jumps[0].3)),
        "{retried_user}"
    );
    assert!(events.iter().any(|log| matches!(
        &log.kind,
        LogKind::Artifact { record }
            if record.contract == "Attribution"
                && record.unit == part(chapter, 1)
                && record.status == Status::Rejected
                && record.key == old_one.key
                && record.hash == old_one.hash
    )));
    let current_one = ws
        .ledger()
        .current("Attribution", &part(chapter, 1))
        .unwrap()
        .clone();
    assert_ne!(current_one.key, old_one.key);
    let current_two = ws
        .ledger()
        .current("Attribution", &part(chapter, 2))
        .unwrap();
    assert_eq!(current_two.key, old_two.key);
    assert_eq!(current_two.hash, old_two.hash);
    let after_two: Attribution = ws
        .get(&part(chapter, 2), Some(StepId::DigestAttribution))
        .unwrap()
        .unwrap();
    assert_eq!(after_two, before_two);
    let staging_two_calls = events
        .iter()
        .filter(|log| {
            matches!(
                &log.kind,
                LogKind::Call { unit: at, step, .. }
                    if *at == part(chapter, 2) && *step == StepId::DigestStaging
            )
        })
        .count();
    assert_eq!(staging_two_calls, 1);
    let staged_one: StagedPart = ws
        .get(&part(chapter, 1), Some(StepId::DigestStaging))
        .unwrap()
        .unwrap();
    assert_eq!(
        staged_one.lines[0].speaker,
        Speaker::Entity { id: EntityId(1) }
    );
    assert_eq!(staged_one.lines[0].text, "Hello.Hi there.");
    assert_eq!(staged_one.part, id1);
    let staged_two: StagedPart = ws
        .get(&part(chapter, 2), Some(StepId::DigestStaging))
        .unwrap()
        .unwrap();
    assert_eq!(staged_two.part, id2);
}

#[test]
fn a_second_jump_on_the_same_unit_fails_with_jump_spent() {
    let rig = Rig::new();
    let chapter = ChapterId::from_url("https://e.com/1");
    let id = part_id(chapter, 1);
    let e1 = event(chapter, 1);
    let e2 = event(chapter, 2);
    let server = Server::responding(move |_, request| {
        let (system, _) = message_of(request);
        let content = if system.contains("Group consecutive events") {
            json!({
                "lines": [{ "sources": [e1.to_string(), e2.to_string()] }],
                "dropped": [],
            })
        } else {
            json!({
                "anonymous": [{ "key": "a", "profile": "woman+young" }],
                "speakers": [
                    { "event": e1.to_string(), "as": "E-1" },
                    { "event": e2.to_string(), "as": "anon:a" },
                ],
                "thoughts": [],
            })
        };
        vec![replying(&content.to_string())]
    });
    with_provider(&rig, &server, true);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello. Hi.");
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[
            ("Hello.", EventType::Dialogue),
            ("Hi.", EventType::Dialogue),
        ],
    );
    add_change(&rig, &change(chapter, vec![entity(1, "Mai Lan")]));
    seed_attribution(
        &rig,
        &part(chapter, 1),
        &attribution(
            id,
            vec![
                (event(chapter, 1), Speaker::Entity { id: EntityId(1) }),
                (event(chapter, 2), Speaker::Unnumbered { n: 1 }),
            ],
            vec![(1, "woman+young")],
            vec![EntityId(1)],
            Vec::new(),
        ),
    );
    rig.function(
        "jump_to_attribution.lua",
        r#"return {
  point = "digest.staging",
  gate = function(ctx, output)
    local attr = (ctx.input or {}).Attribution or {}
    local spks = attr.speakers or {}
    if #spks >= 2 and spks[1].speaker.kind ~= spks[2].speaker.kind then
      return {
        action = "jump",
        to = "digest.attribution",
        scope = "part",
        code = "speaker_conflict",
        feedback = "Events have different speakers.",
        why = "test jump_spent",
      }
    end
    return { action = "next" }
  end,
}
"#,
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let first = runner
        .run(StepId::DigestStaging, &part(chapter, 1))
        .unwrap();
    assert!(matches!(
        first,
        Outcome::Jump {
            to: StepId::DigestAttribution,
            scope: Scope::Part,
            ..
        }
    ));
    assert_eq!(
        runner
            .run(StepId::DigestAttribution, &part(chapter, 1))
            .unwrap(),
        Outcome::Next
    );
    let second = runner
        .run(StepId::DigestStaging, &part(chapter, 1))
        .unwrap();
    drop(runner);
    let Outcome::Fail(failure) = second else {
        panic!("expected a failure, got {second:?}");
    };
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "jump_spent");
    assert_eq!(
        failure.why,
        format!("digest.staging on part {id} already jumped to digest.attribution")
    );
    let events = ws.ledger().events();
    let jumps = events
        .iter()
        .filter(|log| matches!(&log.kind, LogKind::Jump { .. }))
        .count();
    assert_eq!(jumps, 1);
    let rejected = events
        .iter()
        .filter(|log| {
            matches!(
                &log.kind,
                LogKind::Artifact { record }
                    if record.contract == "StagedPart"
                        && record.unit == part(chapter, 1)
                        && record.status == Status::Rejected
            )
        })
        .count();
    assert_eq!(rejected, 2);
    assert!(ws
        .get::<StagedPart>(&part(chapter, 1), Some(StepId::DigestStaging))
        .unwrap()
        .is_none());
    assert_eq!(server.hits(), 3);
}

fn rejected_copy(
    events: &[crate::ledger::LogEvent],
    original: &crate::ledger::ArtifactRecord,
) -> bool {
    events.iter().any(|log| {
        matches!(
            &log.kind,
            LogKind::Artifact { record }
                if record.contract == original.contract
                    && record.unit == original.unit
                    && record.status == Status::Rejected
                    && record.key == original.key
                    && record.hash == original.hash
        )
    })
}

#[test]
fn a_judge_jump_to_repair_restarts_repair_with_feedback() {
    let rig = Rig::new();
    let judge_hits = Arc::new(AtomicUsize::new(0));
    let counter = judge_hits.clone();
    let server = Server::responding(move |_, request| {
        let (system, _) = message_of(request);
        let content = if system.contains("Proofread the text.") {
            r#"{"text":"Hello.","edits":[]}"#.to_owned()
        } else if system.contains("Judge") {
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            let accepted = matches!(n, 1 | 3);
            format!(r#"{{"accepted":{accepted},"findings":[]}}"#)
        } else {
            String::new()
        };
        vec![replying(&content)]
    });
    with_provider(&rig, &server, false);
    rig.setting("features.judge", json!(true));
    rig.function("repair", REPAIR_TEST);
    rig.function("judge", JUDGE_ACCEPT);
    let chapter = rig.seed_source("Hello.");
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestPrepare).unwrap();
    plan.jobs.retain(|job| {
        matches!(
            job.step,
            StepId::DigestRepair | StepId::DigestJudge | StepId::DigestPrepare
        )
    });
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(judge_hits.load(Ordering::SeqCst), 1);
    let old_text = ws
        .ledger()
        .current("ChapterText", &unit(chapter))
        .unwrap()
        .clone();
    let old_judgment = ws
        .ledger()
        .current("Judgment", &part(chapter, 1))
        .unwrap()
        .clone();
    let old_prepared = ws
        .ledger()
        .current("PreparedPart", &part(chapter, 1))
        .unwrap()
        .clone();
    let old_repair_call_key = ws
        .ledger()
        .events()
        .iter()
        .find_map(|log| match &log.kind {
            LogKind::Call {
                step: StepId::DigestRepair,
                key,
                ..
            } => Some(*key),
            _ => None,
        })
        .unwrap();
    rig.function("judge", JUDGE_JUMP);
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestPrepare).unwrap();
    plan.jobs.retain(|job| {
        matches!(
            job.step,
            StepId::DigestRepair | StepId::DigestJudge | StepId::DigestPrepare
        )
    });
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(judge_hits.load(Ordering::SeqCst), 3);
    let events = ws.ledger().events();
    assert!(rejected_copy(events, &old_text));
    assert!(rejected_copy(events, &old_judgment));
    assert!(rejected_copy(events, &old_prepared));
    let jumps: Vec<String> = events
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Jump {
                unit: target,
                from,
                to,
                feedback,
            } if *target == unit(chapter)
                && *from == StepId::DigestJudge
                && *to == StepId::DigestRepair =>
            {
                Some(feedback.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        jumps,
        ["The judge rejected the part. Keep the meaning of the source."]
    );
    let repair_calls: Vec<(Key, String)> = events
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Call {
                step: StepId::DigestRepair,
                key,
                call,
                ..
            } => {
                let blob: Value = ws.store().get_json(call).unwrap();
                Some((
                    *key,
                    blob["messages"][1]["content"].as_str().unwrap().to_owned(),
                ))
            }
            _ => None,
        })
        .collect();
    assert_eq!(repair_calls.len(), 2);
    assert_eq!(repair_calls[0].0, old_repair_call_key);
    assert_ne!(repair_calls[1].0, old_repair_call_key);
    assert!(
        repair_calls[1]
            .1
            .ends_with(&format!("Feedback:\n{}", jumps[0])),
        "{}",
        repair_calls[1].1
    );
    let new_text = ws
        .ledger()
        .current("ChapterText", &unit(chapter))
        .unwrap()
        .clone();
    assert_ne!(new_text.key, old_text.key);
    assert!(ws
        .get::<Judgment>(&part(chapter, 1), Some(StepId::DigestJudge))
        .unwrap()
        .is_some());
    assert!(ws
        .get::<PreparedPart>(&part(chapter, 1), Some(StepId::DigestPrepare))
        .unwrap()
        .is_some());
    apply(
        rig.root.path(),
        &Op::Redo {
            workspace: "mybook".to_owned(),
            from: StepId::DigestJudge,
            units: vec![unit(chapter)],
        },
        false,
    )
    .unwrap();
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestPrepare).unwrap();
    plan.jobs
        .retain(|job| matches!(job.step, StepId::DigestJudge));
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].1.kind, FailureKind::Permanent);
    assert_eq!(report.failed[0].1.code, "jump_spent");
    assert_eq!(judge_hits.load(Ordering::SeqCst), 4);
    let jumps = ws
        .ledger()
        .events()
        .iter()
        .filter(|log| matches!(&log.kind, LogKind::Jump { .. }))
        .count();
    assert_eq!(jumps, 1);
}

fn hook_fn(function: &crate::script::Script, hook: Hook) -> mlua::Function {
    match hook {
        Hook::Prompt => match &function.parts.prompt {
            Some(Prompt::Built(f)) => f.clone(),
            _ => panic!("{} has no built prompt", function.id),
        },
        Hook::Post => function.parts.post.clone().expect("post"),
        Hook::Gate => function.parts.gate.clone().expect("gate"),
        _ => panic!("no part for {hook:?}"),
    }
}

fn call_hook(
    pool: &Chain,
    function: &crate::script::Script,
    hook: Hook,
    input: &Value,
    book: &Value,
    vocab: &Value,
    args: &[Value],
) -> Value {
    let vm = pool.vm(function);
    let said = Rc::new(RefCell::new(Said::default()));
    let ctx = vm
        .context(
            &LuaContext {
                stage: function.step.stage().name(),
                step: function.step.name(),
                scope: "part",
                unit: "part test",
                part: None,
                attempt: 1,
                params: &function.params,
                input,
                artifacts: input,
                model: &Value::Null,
                book,
                vocab,
                settings: &Value::Null,
                feedback: &[],
                jumps: &Value::Array(Vec::new()),
                seed: 1,
            },
            &said,
        )
        .unwrap();
    let mut all = vec![ctx];
    for arg in args {
        all.push(vm.to_lua(arg).unwrap());
    }
    vm.call(&hook_fn(function, hook), all)
        .unwrap()
        .and_then(|back| vm.from_lua(&back).ok())
        .unwrap()
}

#[test]
fn the_core_functions_of_attribution_and_staging_load() {
    let pool = crate::testkit::core_chain();
    let attribution = pool.script("core/attribution").unwrap();
    let staging = pool.script("core/staging").unwrap();
    assert_eq!(attribution.step, StepId::DigestAttribution);
    assert_eq!(staging.step, StepId::DigestStaging);
    assert!(matches!(attribution.parts.prompt, Some(Prompt::Built(_))));
    assert!(matches!(staging.parts.prompt, Some(Prompt::Built(_))));
    assert!(attribution.parts.post.is_some());
    assert!(attribution.parts.gate.is_some());
    assert!(staging.parts.post.is_some());
    assert!(staging.parts.gate.is_some());
    let chapter = ChapterId::from_url("https://e.com/1");
    let id = part_id(chapter, 1);
    let e1 = event(chapter, 1);
    let e2 = event(chapter, 2);
    let prepared = json!({
        "id": id.to_string(),
        "start": 0,
        "end": 13,
        "events": [
            { "id": e1.to_string(), "kind": "narration", "text": "Mai Lan waits." },
            { "id": e2.to_string(), "kind": "dialogue", "text": "The old man speaks." },
        ],
    });
    let vocab = json!({ "anonymous": ["woman+young", "man+adult"] });
    let empty_book = json!({ "Bible": Bible::empty() });
    let attribution_input = json!({
        "PreparedPart": prepared,
        "Bible": { "entities": [] },
    });
    let blocks = call_hook(
        &pool,
        attribution,
        Hook::Prompt,
        &attribution_input,
        &empty_book,
        &vocab,
        &[],
    );
    let text: String = blocks
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Attribute every event in this part to a speaker."),
        "{text}"
    );
    assert!(
        text.contains("No known entity is named in this part."),
        "{text}"
    );
    assert!(
        text.contains("Anonymous profiles: woman+young, man+adult."),
        "{text}"
    );
    assert!(
        text.contains("Every event needs one legal speaker"),
        "{text}"
    );
    let raw = json!({
        "anonymous": [],
        "speakers": [{ "event": e2.to_string(), "as": "new:the old man" }],
        "thoughts": [],
    });
    let output = call_hook(
        &pool,
        attribution,
        Hook::Post,
        &attribution_input,
        &empty_book,
        &vocab,
        &[raw],
    );
    assert_eq!(output["unresolved"][0]["name"], "the old man");
    let verdict = call_hook(
        &pool,
        attribution,
        Hook::Gate,
        &attribution_input,
        &empty_book,
        &vocab,
        &[output],
    );
    assert_eq!(verdict["action"], "jump");
    assert_eq!(verdict["to"], "digest.bible");
    assert_eq!(verdict["scope"], "chapter");
    assert_eq!(verdict["code"], "unknown_speaker");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains(&id.to_string()), "{feedback}");
    assert!(feedback.contains(&e2.to_string()), "{feedback}");
    assert!(feedback.contains("The old man speaks."), "{feedback}");
    assert!(feedback.contains("the old man"), "{feedback}");

    let staging_input = json!({
        "PreparedPart": prepared,
        "Attribution": {
            "part": id.to_string(),
            "speakers": [
                { "event": e1.to_string(), "speaker": { "kind": "narrator" } },
                { "event": e2.to_string(), "speaker": { "kind": "entity", "id": "E-1" } },
            ],
            "roster": ["E-1"],
            "anonymous": [],
            "thoughts": [],
        },
    });
    let blocks = call_hook(
        &pool,
        staging,
        Hook::Prompt,
        &staging_input,
        &empty_book,
        &json!(null),
        &[],
    );
    let text: String = blocks
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Group consecutive events into lines by speaker."),
        "{text}"
    );
    assert!(text.contains("Omit either field when you do not need it."), "{text}");
    assert!(text.contains("omit tokens or use []"), "{text}");
    let staging_input = json!({
        "PreparedPart": {
            "id": id.to_string(),
            "start": 0,
            "end": 12,
            "events": [
                { "id": e1.to_string(), "kind": "dialogue", "text": "Hello." },
                { "id": e2.to_string(), "kind": "dialogue", "text": "Hi there." },
            ],
        },
        "Attribution": {
            "part": id.to_string(),
            "speakers": [
                { "event": e1.to_string(), "speaker": { "kind": "entity", "id": "E-1" } },
                { "event": e2.to_string(), "speaker": { "kind": "unnumbered", "n": 1 } },
            ],
            "roster": ["E-1"],
            "anonymous": [{ "n": 1, "profile": "woman+young" }],
            "thoughts": [],
        },
    });
    let raw = json!({
        "lines": [{ "sources": [e1.to_string(), e2.to_string()] }],
        "dropped": [],
    });
    let output = call_hook(
        &pool,
        staging,
        Hook::Post,
        &staging_input,
        &empty_book,
        &json!(null),
        &[raw],
    );
    assert_eq!(output["lines"].as_array().unwrap().len(), 2);
    assert_eq!(output["lines"][0]["text"], "Hello.");
    assert_eq!(output["lines"][0]["speaker"]["kind"], "entity");
    assert_eq!(output["lines"][1]["text"], "Hi there.");
    assert_eq!(output["lines"][1]["speaker"]["kind"], "unnumbered");
    let unsplit = json!({
        "part": id.to_string(),
        "lines": [{
            "id": e1.to_string(),
            "sources": [e1.to_string(), e2.to_string()],
            "speaker": { "kind": "entity", "id": "E-1" },
            "text": "Hello.Hi there.",
            "mood": [],
            "tokens": [],
        }],
        "dropped": [],
    });
    let verdict = call_hook(
        &pool,
        staging,
        Hook::Gate,
        &staging_input,
        &empty_book,
        &json!(null),
        &[unsplit],
    );
    assert_eq!(verdict["action"], "retry");
    assert_eq!(verdict["code"], "speaker_conflict");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains(&id.to_string()), "{feedback}");
    assert!(feedback.contains(&e1.to_string()), "{feedback}");
    assert!(feedback.contains(&e2.to_string()), "{feedback}");

    let bad_speakers = json!({
        "part": id.to_string(),
        "speakers": [
            { "event": e1.to_string(), "speaker": { "kind": "narrator" } },
            { "event": e2.to_string(), "speaker": { "kind": "narrator" } },
        ],
        "roster": [],
        "anonymous": [],
        "thoughts": [],
    });
    let verdict = call_hook(
        &pool,
        attribution,
        Hook::Gate,
        &attribution_input,
        &empty_book,
        &vocab,
        &[bad_speakers],
    );
    assert_eq!(verdict["code"], "speaker_rule");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains(&e2.to_string()), "{feedback}");
    assert!(feedback.contains("dialogue as narrator"), "{feedback}");
    assert!(feedback.contains("The old man speaks."), "{feedback}");
    assert!(feedback.contains("Legal answer:"), "{feedback}");

    let token_staging_input = json!({
        "PreparedPart": {
            "id": id.to_string(),
            "start": 0,
            "end": 6,
            "events": [
                { "id": e1.to_string(), "kind": "dialogue", "text": "Hello." },
            ],
        },
        "Attribution": {
            "part": id.to_string(),
            "speakers": [
                { "event": e1.to_string(), "speaker": { "kind": "entity", "id": "E-1" } },
            ],
            "roster": ["E-1"],
            "anonymous": [],
            "thoughts": [],
        },
    });
    let raw = json!({
        "lines": [{
            "sources": [e1.to_string()],
            "tokens": [{ "class": "sfx", "phrase": "Hi", "start": 0, "end": 2, "reason": "test" }],
        }],
        "dropped": [],
    });
    let output = call_hook(
        &pool,
        staging,
        Hook::Post,
        &token_staging_input,
        &empty_book,
        &json!(null),
        &[raw],
    );
    let verdict = call_hook(
        &pool,
        staging,
        Hook::Gate,
        &token_staging_input,
        &empty_book,
        &json!(null),
        &[output],
    );
    assert_eq!(verdict["code"], "bad_tokens");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains("Line 1"), "{feedback}");
    assert!(feedback.contains(&e1.to_string()), "{feedback}");
    assert!(feedback.contains("6 characters"), "{feedback}");
    assert!(feedback.contains("that span is \"He\""), "{feedback}");
    assert!(feedback.contains("omit tokens"), "{feedback}");
}
