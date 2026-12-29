//! `render.lines`: one `TakeSpec` per line, with a title take first when it is
//! on (spec §4, §6, §10, §16).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{json, Value};

use crate::chain::Chain;
use crate::contracts::TakeSpec;
use crate::engine::voice_key;
use crate::ids::{ChapterId, TakeId, Unit};
use crate::keys::{artifact_key, sha256, Hash32, Key};
use crate::lua::{Context, Said};
use crate::steps::StepId;
use crate::workspace::Workspace;

/// One take `render.lines` expects for a chapter.
pub struct PlannedTake {
    pub unit: Unit,
    pub key: Key,
    pub value: Value,
}

/// The takes of a chapter, in order: the title when announced, then lines.
pub fn plan_takes(
    ws: &Workspace,
    chain: &Chain,
    chapter: ChapterId,
    script_key: Key,
    title: &str,
    input: &Value,
    implementation: Hash32,
) -> Result<Vec<PlannedTake>, String> {
    let raw = run_program(ws, chain, chapter, input)?;
    takes_from_value(chapter, script_key, title, chain, implementation, &raw)
}

fn run_program(
    ws: &Workspace,
    chain: &Chain,
    chapter: ChapterId,
    input: &Value,
) -> Result<Value, String> {
    let script = chain
        .program(StepId::RenderLines)
        .ok_or_else(|| "render.lines has no program".to_owned())?;
    let program = script
        .parts
        .program
        .as_ref()
        .ok_or_else(|| "render.lines has no program".to_owned())?;
    let vm = chain.vm(script);
    let said: Rc<RefCell<Said>> = Rc::new(RefCell::new(Said::default()));
    let settings = ws.settings().to_json();
    let vocab = chain.vocab_for_call();
    let model = match chain.engine() {
        Some(engine) => engine.manifest.clone(),
        None => json!({}),
    };
    let unit = format!("chapter {chapter}");
    let ctx = vm
        .context(
            &Context {
                stage: StepId::RenderLines.stage().name(),
                step: StepId::RenderLines.name(),
                scope: "chapter",
                unit: &unit,
                part: None,
                attempt: 1,
                params: &script.params,
                input,
                artifacts: input,
                model: &model,
                book: &Value::Null,
                vocab: &vocab,
                settings: &settings,
                feedback: &[],
                jumps: &Value::Array(Vec::new()),
                seed: 0,
            },
            &said,
        )
        .map_err(|e| e.to_string())?;
    let table = match ctx {
        mlua::Value::Table(table) => table,
        _ => return Err("render.lines context is not a table".to_owned()),
    };
    let net = crate::host::Net::new(
        ws.store().clone(),
        chain.allow_private(),
        crate::host::delay(),
    )
    .map_err(|e| e.to_string())?;
    let net = Rc::new(RefCell::new(net));
    crate::host::on_ctx(vm, &table, script, net, ws.store().clone()).map_err(|e| e.to_string())?;
    let back = vm
        .call(
            program,
            vec![
                mlua::Value::Table(table),
                vm.to_lua(input).map_err(|e| e.to_string())?,
            ],
        )
        .map_err(|e| e.to_string())?;
    match back {
        Some(value) => vm.from_lua(&value).map_err(|e| e.to_string()),
        None => Err("render.lines program returned nothing".to_owned()),
    }
}

pub(crate) fn takes_from_value(
    chapter: ChapterId,
    script_key: Key,
    title: &str,
    chain: &Chain,
    implementation: Hash32,
    raw: &Value,
) -> Result<Vec<PlannedTake>, String> {
    let engine_key = chain
        .engine_key()
        .ok_or_else(|| "render.lines needs an engine".to_owned())?;
    let Value::Array(items) = raw else {
        return Err("render.lines program returned no takes".to_owned());
    };
    let title_key = Key::from(sha256(title.as_bytes()));
    let mut takes = Vec::with_capacity(items.len());
    for item in items {
        let spec: TakeSpec =
            serde_json::from_value(item.clone()).map_err(|e| format!("not a TakeSpec: {e}"))?;
        let vkey = voice_key(&spec.voice, &engine_key);
        let key = match spec.id {
            TakeId::Title {
                chapter: id_chapter,
            } => {
                if id_chapter != chapter {
                    return Err(format!("TakeSpec names another chapter, not {chapter}"));
                }
                artifact_key(
                    "TakeSpec",
                    1,
                    &[script_key, engine_key, vkey, title_key],
                    implementation,
                    Some(0),
                )
            }
            TakeId::Line {
                chapter: id_chapter,
                ..
            } => {
                if id_chapter != chapter {
                    return Err(format!("TakeSpec names another chapter, not {chapter}"));
                }
                artifact_key(
                    "TakeSpec",
                    1,
                    &[script_key, engine_key, vkey],
                    implementation,
                    Some(spec.salt),
                )
            }
            TakeId::Sound { .. } => {
                return Err("render.lines made a sound take".to_owned());
            }
        };
        let unit = take_unit(spec.id);
        let value = serde_json::to_value(&spec).map_err(|e| e.to_string())?;
        takes.push(PlannedTake { unit, key, value });
    }
    Ok(takes)
}

pub fn take_unit(id: TakeId) -> Unit {
    Unit::Take { id }
}

/// Whether one planned take has a current accepted `TakeSpec` with this content.
pub fn take_current(ws: &Workspace, take: &PlannedTake) -> bool {
    let content = serde_json::to_vec(&take.value).ok().map(|bytes| sha256(&bytes));
    ws.ledger()
        .latest("TakeSpec", &take.unit, Some(StepId::RenderLines))
        .is_some_and(|record| record.key == take.key || content == Some(record.hash))
}

/// Whether every planned take has a current accepted `TakeSpec` under its key.
pub fn takes_current(ws: &Workspace, planned: &[PlannedTake]) -> bool {
    planned.iter().all(|take| take_current(ws, take))
}

/// The attempts already spent on the planned takes that are not current.
pub fn attempts_spent(ws: &Workspace, planned: &[PlannedTake]) -> u32 {
    planned
        .iter()
        .filter(|take| !take_current(ws, take))
        .map(|take| {
            ws.ledger()
                .attempts("TakeSpec", &take.unit, StepId::RenderLines, &take.key)
        })
        .max()
        .unwrap_or(0)
}

/// The lines of a chapter that have a current `TakeSpec`, in plan order.
pub fn known_takes(ws: &Workspace, chapter: ChapterId) -> Vec<TakeId> {
    let mut seen: Vec<TakeId> = Vec::new();
    for event in ws.ledger().events().iter().rev() {
        let crate::ledger::LogKind::Artifact { record } = &event.kind else {
            continue;
        };
        if record.status != crate::ledger::Status::Accepted
            || record.contract != "TakeSpec"
            || record.step != Some(StepId::RenderLines)
        {
            continue;
        }
        let Unit::Take {
            id: id @ (TakeId::Title { .. } | TakeId::Line { .. }),
        } = record.unit
        else {
            continue;
        };
        if id.chapter() != chapter || seen.contains(&id) {
            continue;
        }
        if ws.ledger().current("TakeSpec", &record.unit).is_some() {
            seen.push(id);
        }
    }
    seen.sort_by_key(|id| match id {
        TakeId::Title { .. } => (0u8, 0u32),
        TakeId::Line { line, .. } => (1u8, line.n),
        TakeId::Sound { cue, .. } => (2u8, *cue),
    });
    seen
}

/// Whether a take's accepted `Take` was written for the current `TakeSpec` and engine.
pub(crate) fn saved_take_current(ws: &Workspace, unit: &Unit) -> bool {
    let Some(record) = ws
        .ledger()
        .latest("Take", unit, Some(StepId::RenderSpeak))
    else {
        return false;
    };
    let Some(spec) = ws.ledger().current("TakeSpec", unit) else {
        return false;
    };
    let engine_name = match ws.settings().get("models.engine") {
        Some(Value::String(name)) => name.trim().to_owned(),
        Some(Value::Array(names)) => names
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|name| !name.is_empty())
            .unwrap_or("")
            .to_owned(),
        _ => String::new(),
    };
    if engine_name.is_empty() {
        return false;
    }
    let engine_key = crate::keys::KeyBuilder::new()
        .text("Engine")
        .text(&engine_name)
        .finish();
    let mut keys = vec![Key::from(spec.hash), engine_key];
    if let Some(feedback) = ws.ledger().jump_feedback(unit, StepId::RenderSpeak) {
        keys.push(Key::from(sha256(feedback.as_bytes())));
    }
    let implementation = crate::keys::impl_hash(
        StepId::RenderSpeak,
        crate::decl(StepId::RenderSpeak).version,
        &[],
    );
    let Ok(version) = crate::contracts::version("Take") else {
        return false;
    };
    let key = artifact_key("Take", version[0], &keys, implementation, None);
    record.key == key
}
