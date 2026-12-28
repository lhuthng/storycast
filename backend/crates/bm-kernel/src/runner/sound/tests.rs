use super::fixtures::*;
use super::*;

use std::sync::{Arc, Mutex};

use crate::contracts::{
    Anchor, CueKind, Edge, Event, EventType, LinePos, PreparedPart, Script, SoundCues, Warning,
};
use crate::ids::{PartId, Speaker};
use crate::keys::Key;
use crate::ledger::{LogKind, Status};
use crate::runner::schedule::{self, State};
use crate::runner::{lay, Laying};
use crate::testkit::{unit, Rig, Server};

#[test]
fn digest_sound_asks_once_with_every_staged_line_and_fills_cues_from_the_pack_vocabulary() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.Swords ring.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    let e2 = event(chapter, 2);
    let (_, s1) = seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    let (_, s2) = seed_part(
        &rig,
        chapter,
        2,
        vec![line(e2, Speaker::Narrator, "Swords ring.")],
    );
    let answer = json!({
        "cues": [
            { "anchor": "start", "kind": "bed", "tags": ["forest", "day"], "negative_tags": ["night"] },
            { "anchor": format!("after:{e2}"), "kind": "music", "tags": ["calm"], "hold": 0.5, "level": 0.8 },
            { "anchor": "end", "kind": "hit", "tags": ["sword"], "negative_tags": ["day"] }
        ]
    });
    let (server, seen) = capture_server(answer);
    with_sound(&rig, &server, &["sound"]);
    let (mut ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::DigestSound).unwrap() else {
        panic!("digest.sound is ready")
    };
    let model_key = Key::from(
        crate::models::model_plan_key(ws.settings(), Some(pool.providers()), StepId::DigestSound)
            .unwrap(),
    );
    assert_eq!(laid.inputs, [s1, s2, model_key]);
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(server.hits(), 1);
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (system, user) = &seen[0];
        assert!(system.contains("- bed:\n  - forest: forest, day"), "{system}");
        assert!(system.contains("- hit:\n  - sword: sword, battle"), "{system}");
        assert!(system.contains("- music:\n  - calm: calm, night"), "{system}");
        assert!(
            system.contains("A sound used in the last 3 cues is avoided when another fits."),
            "{system}"
        );
        assert!(
            user.contains(&format!("[{e1}] The forest wakes.")),
            "{user}"
        );
        assert!(user.contains(&format!("[{e2}] Swords ring.")), "{user}");
    }
    let record = ws
        .ledger()
        .latest("SoundCues", &unit(chapter), Some(StepId::DigestSound))
        .unwrap();
    assert_eq!(record.key, laid.key);
    assert_eq!(record.status, Status::Accepted);
    assert!(record.warnings.is_empty());
    let cues: SoundCues = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(cues.chapter, chapter);
    assert_eq!(
        cues.cues,
        [
            cue(Anchor::Start, CueKind::Bed, &["forest", "day"], &["night"]),
            Cue {
                anchor: Anchor::Line {
                    line: e2,
                    pos: LinePos::Edge(Edge::End),
                },
                kind: CueKind::Music,
                tags: vec!["calm".to_owned()],
                negative_tags: Vec::new(),
                hold: Some(0.5),
                level: Some(0.8),
            },
            cue(Anchor::End, CueKind::Hit, &["sword"], &["day"]),
        ]
    );
}

#[test]
fn digest_sound_retries_a_bad_cue_then_keeps_the_good_ones_with_a_dropped_warning() {
    // Budget 1: the unmatched cue is dropped with a warning and the rest kept.
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    let answer = json!({
        "cues": [
            { "anchor": "start", "kind": "bed", "tags": ["forest"] },
            { "anchor": "end", "kind": "hit", "tags": ["forest"] }
        ]
    });
    let (server, _) = capture_server(answer);
    with_sound(&rig, &server, &["sound"]);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let record = ws
        .ledger()
        .latest("SoundCues", &unit(chapter), Some(StepId::DigestSound))
        .unwrap();
    assert_eq!(
        record.warnings,
        [json!({ "code": "dropped_cue", "text": "Cue 2 (hit): matches no pool entry" })]
    );
    let cues: SoundCues = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(
        cues.cues,
        [cue(Anchor::Start, CueKind::Bed, &["forest"], &[])]
    );

    // Budget 2: the first bad answer is refused and fed back; the second passes.
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let bad = json!({
        "cues": [
            { "anchor": "start", "kind": "bed", "tags": ["forest"] },
            { "anchor": "end", "kind": "hit", "tags": ["forest"] }
        ]
    });
    let good = json!({ "cues": [{ "anchor": "start", "kind": "bed", "tags": ["forest"] }] });
    let server = Server::responding(move |hit, request| {
        let system = request["messages"][0]["content"].as_str().unwrap_or("");
        let user = request["messages"][1]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        log.lock().unwrap().push((system.to_owned(), user));
        let content = if system.contains("sound cues") {
            if hit == 1 {
                bad.to_string()
            } else {
                good.to_string()
            }
        } else {
            json!({}).to_string()
        };
        vec![replying(&content)]
    });
    with_sound(&rig, &server, &["sound"]);
    rig.setting(
        "budget.asks",
        json!([{ "step": "digest.sound", "asks": 2 }]),
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(server.hits(), 2);
    {
        let seen = seen.lock().unwrap();
        assert!(
            seen[1].1.contains("Cue 2 (hit) matches no pool entry"),
            "{}",
            seen[1].1
        );
    }
    let events = ws.ledger().events();
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        LogKind::Verdict { code: Some(code), by: None, .. } if code == "contract.SoundCues"
    )));
    let rejected = events
        .iter()
        .filter(|event| {
            matches!(
                &event.kind,
                LogKind::Artifact { record }
                    if record.contract == "SoundCues"
                        && record.unit == unit(chapter)
                        && record.status == Status::Rejected
            )
        })
        .count();
    assert_eq!(rejected, 1);
    let record = ws
        .ledger()
        .latest("SoundCues", &unit(chapter), Some(StepId::DigestSound))
        .unwrap();
    assert!(record.warnings.is_empty());
    let cues: SoundCues = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(cues.cues.len(), 1);

    // The Lua gate refuses an unknown tag and names the cue in its feedback.
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let bad = json!({ "cues": [{ "anchor": "start", "kind": "bed", "tags": ["swamp"] }] });
    let good = json!({ "cues": [{ "anchor": "start", "kind": "bed", "tags": ["forest"] }] });
    let server = Server::responding(move |hit, request| {
        let system = request["messages"][0]["content"].as_str().unwrap_or("");
        let user = request["messages"][1]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        log.lock().unwrap().push((system.to_owned(), user));
        let content = if system.contains("sound cues") {
            if hit == 1 {
                bad.to_string()
            } else {
                good.to_string()
            }
        } else {
            json!({}).to_string()
        };
        vec![replying(&content)]
    });
    with_sound(&rig, &server, &["sound"]);
    rig.setting(
        "budget.asks",
        json!([{ "step": "digest.sound", "asks": 2 }]),
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(server.hits(), 2);
    {
        let seen = seen.lock().unwrap();
        assert!(
            seen[1]
                .1
                .contains("Cue 1: tag \"swamp\" is not in the pack's cue vocabulary."),
            "{}",
            seen[1].1
        );
    }
    let verdict = ws
        .ledger()
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            LogKind::Verdict {
                code: Some(code),
                by: Some(by),
                ..
            } if code == "unknown_tag" => Some(by.clone()),
            _ => None,
        });
    assert!(verdict.is_some(), "the Lua gate logged unknown_tag");
    let record = ws
        .ledger()
        .latest("SoundCues", &unit(chapter), Some(StepId::DigestSound))
        .unwrap();
    assert!(record.warnings.is_empty());
    let cues: SoundCues = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(
        cues.cues,
        [cue(Anchor::Start, CueKind::Bed, &["forest"], &[])]
    );
}

#[test]
fn digest_sound_invariants_refuse_unknown_tags_unknown_anchors_and_unmatched_cues() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    forest_pool(&rig);
    rig.setting("sound.packs", json!(["sound"]));
    let e1 = event(chapter, 1);
    let staged = StagedPart {
        part: PartId { chapter, index: 1 },
        lines: vec![line(e1, Speaker::Narrator, "The forest wakes.")],
        dropped: Vec::new(),
    };
    let input = json!({ "StagedPart": [staged] });
    let (ws, pool) = rig.open();
    let check = |cues: Vec<Cue>| {
        let value = serde_json::to_value(SoundCues { chapter, cues }).unwrap();
        crate::invariants::check(
            &ws,
            StepId::DigestSound,
            &unit(chapter),
            &value,
            &pool,
            &input,
        )
    };
    assert_eq!(
        check(vec![cue(Anchor::Start, CueKind::Bed, &["swamp"], &[])]).unwrap_err(),
        "cue 1 has unknown tag \"swamp\""
    );
    assert_eq!(
        check(vec![cue(
            Anchor::Start,
            CueKind::Bed,
            &["forest"],
            &["swamp"]
        )])
        .unwrap_err(),
        "cue 1 has unknown tag \"swamp\""
    );
    let other = event(chapter, 9);
    assert_eq!(
        check(vec![cue(
            Anchor::Line {
                line: other,
                pos: LinePos::Edge(Edge::End),
            },
            CueKind::Bed,
            &["forest"],
            &[]
        )])
        .unwrap_err(),
        format!("cue 1 names line {other}, which is not in this chapter")
    );
    assert_eq!(
        check(vec![cue(Anchor::Start, CueKind::Hit, &["forest"], &[])]).unwrap_err(),
        "cue 1 matches no pool entry"
    );
    assert!(check(vec![cue(Anchor::Start, CueKind::Bed, &["forest"], &[])]).is_ok());

    // The same cue checks hold on an assembled Script.
    let prepared = PreparedPart {
        id: PartId { chapter, index: 1 },
        start: 0,
        end: 17,
        events: vec![Event {
            id: e1,
            kind: EventType::Narration,
            text: "The forest wakes.".to_owned(),
        }],
    };
    let script_input = json!({ "PreparedPart": [prepared] });
    let check_script = |cues: Vec<Cue>| {
        let script = Script {
            chapter,
            anonymous: Vec::new(),
            lines: vec![line(e1, Speaker::Narrator, "The forest wakes.")],
            cues,
            dropped: Vec::new(),
            warnings: Vec::new(),
        };
        let value = serde_json::to_value(script).unwrap();
        crate::invariants::check(
            &ws,
            StepId::DigestAssemble,
            &unit(chapter),
            &value,
            &pool,
            &script_input,
        )
    };
    assert_eq!(
        check_script(vec![cue(Anchor::Start, CueKind::Bed, &["swamp"], &[])]).unwrap_err(),
        "cue 1 has unknown tag \"swamp\""
    );
    let other = event(chapter, 9);
    assert_eq!(
        check_script(vec![cue(
            Anchor::Line {
                line: other,
                pos: LinePos::Edge(Edge::End),
            },
            CueKind::Bed,
            &["forest"],
            &[]
        )])
        .unwrap_err(),
        format!("cue 1 names line {other}, which is not in this chapter")
    );
    assert_eq!(
        check_script(vec![cue(Anchor::End, CueKind::Hit, &["forest"], &[])]).unwrap_err(),
        "cue 1 matches no pool entry"
    );
    assert!(check_script(vec![cue(Anchor::Start, CueKind::Bed, &["forest"], &[])]).is_ok());
}

#[test]
fn assemble_copies_sound_cues_and_sound_warnings_into_the_script() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    let (kp, ks) = seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    let answer = json!({
        "cues": [
            { "anchor": "start", "kind": "bed", "tags": ["forest"] },
            { "anchor": "end", "kind": "hit", "tags": ["forest"] }
        ]
    });
    let (server, _) = capture_server(answer);
    with_sound(&rig, &server, &["sound"]);
    let (mut ws, pool) = rig.open();
    {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::DigestSound, &unit(chapter)).unwrap(),
            Outcome::Next
        );
    }
    let sound_key = crate::keys::Key::from(
        ws.ledger()
            .current("SoundCues", &unit(chapter))
            .unwrap()
            .hash,
    );
    let kept: SoundCues = ws
        .store()
        .get_json(
            &ws.ledger()
                .current("SoundCues", &unit(chapter))
                .unwrap()
                .hash,
        )
        .unwrap();
    assert_eq!(kept.cues.len(), 1);
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::DigestAssemble).unwrap()
    else {
        panic!("digest.assemble is ready")
    };
    assert_eq!(laid.inputs, [kp, ks, sound_key]);
    assert_eq!(
        laid.input["SoundCues"]["cues"],
        serde_json::to_value(&kept.cues).unwrap()
    );
    {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::DigestAssemble, &unit(chapter)).unwrap(),
            Outcome::Next
        );
    }
    let script: Script = ws
        .get(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert_eq!(script.cues, kept.cues);
    assert_eq!(
        script.warnings,
        [Warning {
            code: "dropped_cue".to_owned(),
            text: "Cue 2 (hit): matches no pool entry".to_owned(),
        }]
    );
}

#[test]
fn digest_sound_accepts_inline_markers_and_snaps_unspeakable_edges() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    let e2 = event(chapter, 2);
    let e3 = event(chapter, 3);
    seed_part(
        &rig,
        chapter,
        1,
        vec![
            line(e1, Speaker::Narrator, "The forest wakes."),
            line(e2, Speaker::Narrator, "\"Watch out!\""),
            line(e3, Speaker::Narrator, "\"Take this!\""),
        ],
    );
    let answer = json!({
        "cues": [
            { "id": 1, "kind": "bed", "tags": ["forest"], "at": "start" },
            { "id": 2, "kind": "hit", "tags": ["sword"] },
            { "id": 3, "kind": "hit", "tags": ["sword"] },
            { "id": 4, "kind": "hit", "tags": ["sword"] },
            { "id": 5, "kind": "music", "tags": ["calm"], "at": "end" }
        ],
        "lines": [
            { "id": e1.to_string(), "text": "The <c2> forest wakes." },
            { "id": e2.to_string(), "text": "\"<c3> Watch out!\"" },
            { "id": e3.to_string(), "text": "\"Take this! <c4>\"" }
        ]
    });
    let (server, _) = capture_server(answer);
    with_sound(&rig, &server, &["sound"]);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let record = ws
        .ledger()
        .latest("SoundCues", &unit(chapter), Some(StepId::DigestSound))
        .unwrap();
    let cues: SoundCues = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(
        cues.cues.iter().map(|cue| cue.anchor).collect::<Vec<_>>(),
        [
            Anchor::Start,
            Anchor::Line {
                line: e1,
                pos: LinePos::Offset(4),
            },
            Anchor::Line {
                line: e2,
                pos: LinePos::Edge(Edge::Start),
            },
            Anchor::Line {
                line: e3,
                pos: LinePos::Edge(Edge::End),
            },
            Anchor::End,
        ]
    );
}

#[test]
fn digest_sound_retries_malformed_cues_and_lines_lists() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    let bad = json!({ "cues": "not-a-list", "lines": "also-not-a-list" });
    let good = json!({
        "cues": [{ "anchor": "start", "kind": "bed", "tags": ["forest"] }]
    });
    let server = Server::responding(move |hit, request| {
        let system = request["messages"][0]["content"].as_str().unwrap_or("");
        let content = if system.contains("sound cues") {
            if hit == 1 {
                bad.to_string()
            } else {
                good.to_string()
            }
        } else {
            json!({}).to_string()
        };
        vec![replying(&content)]
    });
    with_sound(&rig, &server, &["sound"]);
    rig.setting(
        "budget.asks",
        json!([{ "step": "digest.sound", "asks": 2 }]),
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(server.hits(), 2);
}

#[test]
fn digest_sound_retries_unplaced_and_rewritten_inline_cues_with_feedback() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.");
    forest_pool(&rig);
    let e1 = event(chapter, 1);
    seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let unplaced = json!({
        "cues": [{ "id": 1, "kind": "bed", "tags": ["forest"] }]
    });
    let rewritten = json!({
        "cues": [{ "id": 1, "kind": "bed", "tags": ["forest"] }],
        "lines": [{ "id": e1.to_string(), "text": "The <c1> dark forest wakes." }]
    });
    let good = json!({
        "cues": [{ "id": 1, "kind": "bed", "tags": ["forest"] }],
        "lines": [{ "id": e1.to_string(), "text": "The <c1> forest wakes." }]
    });
    let server = Server::responding(move |hit, request| {
        let system = request["messages"][0]["content"]
            .as_str()
            .unwrap_or("");
        let user = request["messages"][1]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        log.lock().unwrap().push((system.to_owned(), user));
        let content = if system.contains("sound cues") {
            match hit {
                1 => unplaced.to_string(),
                2 => rewritten.to_string(),
                _ => good.to_string(),
            }
        } else {
            json!({}).to_string()
        };
        vec![replying(&content)]
    });
    with_sound(&rig, &server, &["sound"]);
    rig.setting(
        "budget.asks",
        json!([{ "step": "digest.sound", "asks": 3 }]),
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(server.hits(), 3);
    {
        let seen = seen.lock().unwrap();
        assert!(seen[1].1.contains("not placed"), "{}", seen[1].1);
        assert!(seen[2].1.contains("verbatim"), "{}", seen[2].1);
    }
    let events = ws.ledger().events();
    for code in ["bad_placement", "text_mismatch"] {
        assert!(
            events.iter().any(|event| matches!(
                &event.kind,
                LogKind::Verdict { code: Some(found), by: Some(_), .. } if found == code
            )),
            "a Lua gate logged {code}"
        );
    }
    let record = ws
        .ledger()
        .latest("SoundCues", &unit(chapter), Some(StepId::DigestSound))
        .unwrap();
    let cues: SoundCues = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(
        cues.cues[0].anchor,
        Anchor::Line {
            line: e1,
            pos: LinePos::Offset(4),
        }
    );
}

#[test]
fn features_sound_false_skips_the_sound_steps_and_assemble_leaves_cues_empty() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    forest_pool(&rig);
    rig.core();
    let e1 = event(chapter, 1);
    seed_part(
        &rig,
        chapter,
        1,
        vec![line(e1, Speaker::Narrator, "The forest wakes.")],
    );
    rig.setting("features.sound", json!(false));
    rig.setting("sound.packs", json!(["sound"]));
    let (mut ws, pool) = rig.open();
    for step in [StepId::DigestSound, StepId::RenderSound] {
        let laid = lay(&ws, &pool, &unit(chapter), step).unwrap();
        assert!(
            matches!(laid, Laying::Skipped("sound is off")),
            "{step} is skipped with sound off"
        );
        let job = schedule::job(&ws, &pool, &unit(chapter), 1, step).unwrap();
        assert_eq!(job.state, State::Skipped, "{step}");
        assert_eq!(job.asks, 0, "{step}");
    }
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestAssemble, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let script: Script = ws
        .get(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert!(script.cues.is_empty());
    assert!(script.warnings.is_empty());
}
