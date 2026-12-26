use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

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
        action = "back",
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
    assert_eq!(staged_one.lines.len(), 2);
    assert_eq!(
        staged_one.lines[0].speaker,
        Speaker::Entity { id: EntityId(1) }
    );
    assert_eq!(staged_one.lines[0].text, "Hello.");
    assert_eq!(staged_one.lines[1].text, "Hi there.");
    assert_eq!(staged_one.part, id1);
    let staged_two: StagedPart = ws
        .get(&part(chapter, 2), Some(StepId::DigestStaging))
        .unwrap()
        .unwrap();
    assert_eq!(staged_two.part, id2);
}

#[test]
fn a_second_jump_on_the_same_unit_is_allowed_until_budget_is_spent() {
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
        action = "back",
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
    assert!(matches!(
        second,
        Outcome::Jump {
            to: StepId::DigestAttribution,
            scope: Scope::Part,
            ..
        }
    ));
    let events = ws.ledger().events();
    let jumps = events
        .iter()
        .filter(|log| matches!(&log.kind, LogKind::Jump { .. }))
        .count();
    assert_eq!(jumps, 2);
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
    crate::ops::apply(
        rig.root.path(),
        &crate::ops::Op::Redo {
            workspace: "mybook".to_owned(),
            from: StepId::DigestJudge,
            units: vec![unit(chapter)],
        },
        false,
    )
    .unwrap();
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
    assert_eq!(report.failed[0].1.code, "budget_spent");
    assert_eq!(report.failed[0].1.blame, StepId::DigestRepair);
    assert_eq!(judge_hits.load(Ordering::SeqCst), 5);
    let jumps = ws
        .ledger()
        .events()
        .iter()
        .filter(|log| matches!(&log.kind, LogKind::Jump { .. }))
        .count();
    assert_eq!(jumps, 3);
}

