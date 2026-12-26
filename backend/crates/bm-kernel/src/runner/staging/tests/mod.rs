use super::*;
use crate::bible::{
    Bible, BibleChange, EntityChange, EntityKind, NameChange, NameKind, ProgressChange,
};
use crate::chain::Chain;
use crate::contracts::{
    Attribution, Dropped, EditBy, Event, EventType, Judgment, PreparedPart, SpeakerCall,
    StagedPart, Token,
};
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
      return { action = "back",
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
      return { action = "back",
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


mod basic;
mod jumps;
mod hooks;
