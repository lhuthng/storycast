use super::fixtures::*;
use super::*;

use crate::contracts::{Anchor, CueKind, Script, SoundCues, SoundTake};
use crate::failure::FailureKind;
use crate::ids::{ChapterId, Speaker, TakeId};
use crate::job;
use crate::keys::sha256;
use crate::ledger::{LogKind, Status};
use crate::runner::{lay, Laying};
use crate::sounds::seed;
use crate::store::BlobKind;
use crate::testkit::{unit, Rig};

#[test]
fn render_sound_keeps_each_takes_warnings_on_its_own_record() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    ship_pool(
        &rig,
        "sound",
        &[
            (
                "east",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("east-audio", 1.5, None)],
            ),
            (
                "west",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("west-audio", 2.5, None)],
            ),
        ],
    );
    rig.setting("casting.voice_packs", json!(["sound"]));
    rig.function(
        "warn",
        r#"return {
  point = "render.sound.gate",
  gate = function(ctx, output)
    ctx.warn("gate.ran", ctx.step.unit)
    return { action = "next" }
  end,
}"#,
    );
    seed_cues(
        &rig,
        chapter,
        vec![
            cue(Anchor::Start, CueKind::Bed, &["forest"], &[]),
            cue(Anchor::End, CueKind::Bed, &["forest"], &[]),
        ],
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::RenderSound, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    for cue in 1..=2 {
        let (_, record) = take_of(&ws, chapter, cue);
        assert_eq!(
            record.warnings,
            [json!({ "code": "gate.ran", "text": format!("chapter {chapter}") })],
            "cue {cue}"
        );
    }
}

#[test]
fn render_sound_picks_by_tags_and_variety_and_prepares_each_take() {
    let rig = Rig::new();
    let probe = cue(Anchor::Start, CueKind::Bed, &["forest"], &[]);
    let url = (1..=1000)
        .map(|n| format!("https://e.com/{n}"))
        .find(|url| {
            let candidate = ChapterId::from_url(url);
            sounds::seed(candidate, 1, &probe) % 3 == sounds::seed(candidate, 2, &probe) % 3
        })
        .expect("a chapter where window 0 flips the forest pick");
    let chapter = rig.chapter(&url, "One", "The forest wakes.");
    ship_pool(
        &rig,
        "sound",
        &[
            (
                "east",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("east-audio", 1.5, None)],
            ),
            (
                "north",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("north-audio", 2.0, None)],
            ),
            (
                "west",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("west-audio", 2.5, Some("ogg"))],
            ),
            (
                "sword",
                CueKind::Hit,
                &["sword"],
                &[],
                &[("sword-audio", 0.75, None)],
            ),
            (
                "drip",
                CueKind::Bed,
                &["cave", "drip"],
                &[],
                &[("drip-audio", 1.0, None)],
            ),
            (
                "cave",
                CueKind::Bed,
                &["cave"],
                &[],
                &[("cave-audio", 4.0, None)],
            ),
            (
                "river",
                CueKind::Bed,
                &["cave", "river"],
                &[],
                &[("river-audio", 2.0, None)],
            ),
        ],
    );
    rig.setting("casting.voice_packs", json!(["sound"]));
    rig.core();
    let e1 = event(chapter, 1);
    let cues = vec![
        cue(Anchor::Start, CueKind::Bed, &["forest"], &[]),
        cue(Anchor::Before { line: e1 }, CueKind::Bed, &["forest"], &[]),
        cue(Anchor::End, CueKind::Hit, &["sword"], &[]),
        cue(Anchor::End, CueKind::Bed, &["cave", "river"], &["drip"]),
    ];
    seed_cues(&rig, chapter, cues.clone());
    let (mut ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::RenderSound).unwrap() else {
        panic!("render.sound is ready")
    };
    let old_key = laid.key;
    {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::RenderSound, &unit(chapter)).unwrap(),
            Outcome::Next
        );
    }
    let east = sha256(b"east-audio");
    let west = sha256(b"west-audio");
    let (take1, record1) = take_of(&ws, chapter, 1);
    assert_eq!(take1.take.id, TakeId::Sound { chapter, cue: 1 });
    assert_eq!(record1.unit, sounds::take_unit(chapter, 1));
    assert_eq!(record1.key, old_key);
    assert_eq!(record1.step, Some(StepId::RenderSound));
    assert_eq!(record1.status, Status::Accepted);
    assert!(take1.asset == east || take1.asset == west);
    let expected1 = pool
        .sounds()
        .choose(chapter, 1, &cues[0], &[], 3, &[])
        .unwrap();
    assert_eq!(take1.asset, expected1.1.hash);
    assert_eq!(take1.take.audio.kind, BlobKind::Audio);
    assert_eq!(take1.take.audio.hash, take1.asset);
    assert_eq!(take1.take.format, expected1.1.format);
    assert_eq!(take1.take.duration, expected1.1.duration);
    let expected_bytes: &[u8] = if take1.asset == east {
        b"east-audio"
    } else {
        b"west-audio"
    };
    assert_eq!(
        ws.store().get(BlobKind::Audio, &take1.asset).unwrap(),
        expected_bytes
    );

    let (take1_entry, take1_file) = pool
        .sounds()
        .choose(chapter, 1, &cues[0], &[], 3, &[])
        .unwrap();
    assert_eq!(take1.asset, take1_file.hash);
    assert_eq!(
        take1.asset,
        if take1_entry.id == "east" {
            east
        } else if take1_entry.id == "north" {
            sha256(b"north-audio")
        } else {
            west
        }
    );
    let (var_entry, var_file) = pool
        .sounds()
        .choose(
            chapter,
            2,
            &cues[1],
            std::slice::from_ref(&take1_entry.id),
            3,
            &[],
        )
        .unwrap();
    assert_ne!(var_entry.id, take1_entry.id);
    let (take2, _) = take_of(&ws, chapter, 2);
    assert_eq!(take2.take.id, TakeId::Sound { chapter, cue: 2 });
    assert_eq!(take2.asset, var_file.hash);
    let varied_asset = take2.asset;
    let expected_window0 = pool
        .sounds()
        .choose(chapter, 2, &cues[1], &[], 0, &[])
        .unwrap()
        .1
        .hash;
    assert_eq!(expected_window0, take1.asset);
    assert_ne!(expected_window0, varied_asset);

    let (take3, _) = take_of(&ws, chapter, 3);
    assert_eq!(take3.take.id, TakeId::Sound { chapter, cue: 3 });
    assert_eq!(take3.asset, sha256(b"sword-audio"));
    assert_eq!(take3.take.format, "wav");
    assert_eq!(take3.take.duration, 0.75);
    assert_eq!(
        ws.store().get(BlobKind::Audio, &take3.asset).unwrap(),
        b"sword-audio"
    );

    let (take4, _) = take_of(&ws, chapter, 4);
    assert_eq!(take4.asset, sha256(b"river-audio"));

    // A second run writes nothing: every take is current under the key.
    let before = ws.ledger().events().len();
    {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::RenderSound, &unit(chapter)).unwrap(),
            Outcome::Next
        );
    }
    assert_eq!(ws.ledger().events().len(), before);
    drop(ws);

    // Changing variety_window re-keys and the pick follows the pool's own roll.
    rig.setting("sound.variety_window", json!(0));
    let (mut ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::RenderSound).unwrap() else {
        panic!("render.sound is ready")
    };
    assert_ne!(laid.key, old_key);
    let window_key = laid.key;
    {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::RenderSound, &unit(chapter)).unwrap(),
            Outcome::Next
        );
    }
    let (take2, record2) = take_of(&ws, chapter, 2);
    assert_eq!(record2.key, window_key);
    assert_eq!(take2.asset, expected_window0);
    assert_ne!(take2.asset, varied_asset);
    drop(ws);

    // Adding workspace avoids re-keys and changes the pick: river is avoided, cave remains.
    rig.setting("sound.negative_tags", json!(["river"]));
    let (mut ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::RenderSound).unwrap() else {
        panic!("render.sound is ready")
    };
    assert_ne!(laid.key, window_key);
    {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::RenderSound, &unit(chapter)).unwrap(),
            Outcome::Next
        );
    }
    let (take4, _) = take_of(&ws, chapter, 4);
    assert_eq!(take4.asset, sha256(b"cave-audio"));
}

#[test]
fn render_sound_rolls_the_same_way_for_the_same_chapter_position_and_tags() {
    let rig = Rig::new();
    ship_pool(
        &rig,
        "sound",
        &[
            (
                "a",
                CueKind::Bed,
                &["x"],
                &[],
                &[("a1", 1.0, None), ("a2", 1.5, None)],
            ),
            (
                "b",
                CueKind::Bed,
                &["x"],
                &[],
                &[("b1", 2.0, None), ("b2", 2.5, None)],
            ),
        ],
    );
    rig.setting("casting.voice_packs", json!(["sound"]));
    let (_, pool) = rig.open();
    let chapter = ChapterId::from_url("https://e.com/1");
    let one = cue(Anchor::Start, CueKind::Bed, &["x"], &[]);
    let ids: Vec<&str> = pool
        .sounds()
        .matches(&one, &[], 0)
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(ids, ["a", "b"]);
    let first = pool.sounds().choose(chapter, 1, &one, &[], 3, &[]).unwrap();
    let again = pool.sounds().choose(chapter, 1, &one, &[], 3, &[]).unwrap();
    assert_eq!(
        (first.0.id.as_str(), first.1.hash),
        (again.0.id.as_str(), again.1.hash)
    );
    assert_ne!(seed(chapter, 1, &one), seed(chapter, 2, &one));
    assert_ne!(
        seed(chapter, 1, &one),
        seed(ChapterId::from_url("https://e.com/2"), 1, &one)
    );
    assert_ne!(
        seed(chapter, 1, &one),
        seed(chapter, 1, &cue(Anchor::Start, CueKind::Bed, &["y"], &[]))
    );
    // Different positions and tags roll across entries and files.
    let mut picks = std::collections::BTreeSet::new();
    for position in 1..=16 {
        let (entry, file) = pool
            .sounds()
            .choose(chapter, position, &one, &[], 3, &[])
            .unwrap();
        picks.insert((entry.id.clone(), file.hash));
    }
    assert!(picks.len() > 1, "{picks:?}");
}

#[test]
fn render_sound_refuses_a_missing_or_mismatched_asset_and_an_unmatched_cue() {
    // An unmatched cue: the kind has no entry in the pool.
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.");
    ship_pool(
        &rig,
        "sound",
        &[(
            "forest",
            CueKind::Bed,
            &["forest"],
            &[],
            &[("forest-audio", 1.0, None)],
        )],
    );
    rig.setting("casting.voice_packs", json!(["sound"]));
    seed_cues(
        &rig,
        chapter,
        vec![cue(Anchor::Start, CueKind::Hit, &["forest"], &[])],
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::RenderSound, &unit(chapter))
        .unwrap();
    let Outcome::Fail(failure) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "unmatched_cue");
    assert_eq!(failure.why, "cue 1 matches no sound");
    assert!(!ws
        .ledger()
        .events()
        .iter()
        .any(|event| matches!(
            &event.kind,
            LogKind::Artifact { record } if record.contract == "SoundTake" && record.status == Status::Accepted
        )));

    // A missing asset file: the error names the hash.
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.");
    let hash = sha256(b"never-written");
    let lua = format!(
        "return {{ {{ id = \"forest\", mode = \"bed\", tags = {{ \"forest\" }}, files = {{ {{ hash = \"{hash}\", duration = 1 }} }} }} }}\n"
    );
    rig.pack("sound", &[("assets/sounds.lua", &lua)]);
    rig.setting("casting.voice_packs", json!(["sound"]));
    seed_cues(
        &rig,
        chapter,
        vec![cue(Anchor::Start, CueKind::Bed, &["forest"], &[])],
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::RenderSound, &unit(chapter))
        .unwrap();
    let Outcome::Fail(failure) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert!(failure.why.contains(&hash.to_string()), "{}", failure.why);
    assert!(!ws
        .ledger()
        .events()
        .iter()
        .any(|event| matches!(
            &event.kind,
            LogKind::Artifact { record } if record.contract == "SoundTake" && record.status == Status::Accepted
        )));

    // A mismatched asset file: the bytes do not hash to the name.
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.");
    let hash = sha256(b"right-bytes");
    let lua = format!(
        "return {{ {{ id = \"forest\", mode = \"bed\", tags = {{ \"forest\" }}, files = {{ {{ hash = \"{hash}\", duration = 1 }} }} }} }}\n"
    );
    rig.pack(
        "sound",
        &[
            ("assets/sounds.lua", &lua),
            (&format!("assets/files/{hash}"), "wrong-bytes"),
        ],
    );
    rig.setting("casting.voice_packs", json!(["sound"]));
    seed_cues(
        &rig,
        chapter,
        vec![cue(Anchor::Start, CueKind::Bed, &["forest"], &[])],
    );
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::RenderSound, &unit(chapter))
        .unwrap();
    let Outcome::Fail(failure) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert_eq!(failure.code, "missing_asset");
    assert!(failure.why.contains(&hash.to_string()), "{}", failure.why);
    assert!(!ws
        .ledger()
        .events()
        .iter()
        .any(|event| matches!(
            &event.kind,
            LogKind::Artifact { record } if record.contract == "SoundTake" && record.status == Status::Accepted
        )));
}

fn render_rig() -> (Rig, ChapterId, Vec<Cue>) {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.");
    ship_pool(
        &rig,
        "sound",
        &[
            (
                "east",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("east-audio", 1.5, None)],
            ),
            (
                "west",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("west-audio", 2.5, Some("ogg"))],
            ),
            (
                "sword",
                CueKind::Hit,
                &["sword"],
                &[],
                &[("sword-audio", 0.75, None)],
            ),
        ],
    );
    rig.setting("casting.voice_packs", json!(["sound"]));
    rig.core();
    let cues = vec![
        cue(Anchor::Start, CueKind::Bed, &["forest"], &[]),
        cue(Anchor::End, CueKind::Bed, &["forest"], &[]),
        cue(Anchor::End, CueKind::Hit, &["sword"], &[]),
    ];
    seed_cues(&rig, chapter, cues.clone());
    (rig, chapter, cues)
}

#[test]
fn render_sound_runs_through_a_job_packet_and_publishes_the_same_takes() {
    let (first, chapter, _) = render_rig();
    let (mut ws, pool) = first.open();
    let expected: Vec<SoundTake> = {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::RenderSound, &unit(chapter)).unwrap(),
            Outcome::Next
        );
        (1..=3).map(|cue| take_of(&ws, chapter, cue).0).collect()
    };
    drop(ws);

    let (second, chapter, _) = render_rig();
    let (mut ws, pool) = second.open();
    let packet = job::packet(
        &ws,
        &pool,
        pool.origins_root(),
        &unit(chapter),
        StepId::RenderSound,
    )
    .unwrap();
    assert!(packet.entries.iter().any(|entry| {
        entry.kind == BlobKind::Bundle && entry.id == "origins/packs/sound/assets/sounds.lua"
    }));
    for bytes in ["east-audio", "west-audio", "sword-audio"] {
        let hash = sha256(bytes.as_bytes());
        let id = format!("origins/packs/sound/assets/files/{hash}");
        assert!(
            packet
                .entries
                .iter()
                .any(|entry| entry.kind == BlobKind::Bundle && entry.id == id),
            "{id}"
        );
    }
    let cues_record = ws.ledger().current("SoundCues", &unit(chapter)).unwrap();
    assert!(packet
        .entries
        .iter()
        .any(|entry| entry.kind == BlobKind::Text && entry.hash == cues_record.hash));
    let (done, blobs) = {
        let source = job::AtHand::new(&ws, pool.origins_root());
        job::execute(&packet, &source).unwrap()
    };
    assert!(job::publish(&mut ws, &packet, &done, &blobs).unwrap());
    let published: Vec<SoundTake> = (1..=3).map(|cue| take_of(&ws, chapter, cue).0).collect();
    assert_eq!(published, expected);
    let events = ws.ledger().events().len();
    let again = job::publish(&mut ws, &packet, &done, &blobs).unwrap();
    assert!(!again);
    assert_eq!(ws.ledger().events().len(), events);
}

#[test]
fn the_whole_digest_to_sound_takes_runs_from_staged_parts() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "The forest wakes.Swords ring.");
    ship_pool(
        &rig,
        "sound",
        &[
            (
                "forest",
                CueKind::Bed,
                &["forest"],
                &[],
                &[("forest-audio", 12.0, None)],
            ),
            (
                "sword",
                CueKind::Hit,
                &["sword"],
                &[],
                &[("sword-audio", 0.8, None)],
            ),
        ],
    );
    let e1 = event(chapter, 1);
    let e2 = event(chapter, 2);
    let (_, _) = seed_part(
        &rig,
        chapter,
        1,
        vec![
            line(e1, Speaker::Narrator, "The forest wakes."),
            line(e2, Speaker::Narrator, "Swords ring."),
        ],
    );
    let answer = json!({
        "cues": [
            { "anchor": "start", "kind": "bed", "tags": ["forest"] },
            { "anchor": format!("before:{e2}"), "kind": "hit", "tags": ["sword"] }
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
    assert_eq!(server.hits(), 1);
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
    let sound_cues: SoundCues = ws
        .store()
        .get_json(
            &ws.ledger()
                .current("SoundCues", &unit(chapter))
                .unwrap()
                .hash,
        )
        .unwrap();
    assert_eq!(script.cues, sound_cues.cues);
    assert_eq!(script.cues.len(), 2);
    assert!(script.warnings.is_empty());
    {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(
            runner.run(StepId::RenderSound, &unit(chapter)).unwrap(),
            Outcome::Next
        );
    }
    let (take1, _) = take_of(&ws, chapter, 1);
    let (take2, _) = take_of(&ws, chapter, 2);
    assert_eq!(take1.asset, sha256(b"forest-audio"));
    assert_eq!(take2.asset, sha256(b"sword-audio"));

    // A second pass asks the model nothing and records nothing.
    let events = ws.ledger().events().len();
    let hits = server.hits();
    for step in [
        StepId::DigestSound,
        StepId::DigestAssemble,
        StepId::RenderSound,
    ] {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        assert_eq!(runner.run(step, &unit(chapter)).unwrap(), Outcome::Next);
    }
    assert_eq!(server.hits(), hits);
    assert_eq!(ws.ledger().events().len(), events);
}

#[test]
fn render_sound_resolves_cue_then_pool_level_hold_and_loop_onto_the_take() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.");
    let a = sha256(b"a-audio");
    let b = sha256(b"b-audio");
    let lua = format!(
        "return {{\n  {{ id = \"pooled\", mode = \"bed\", tags = {{ \"x\" }}, level = 0.25, hold = 4, files = {{ {{ hash = \"{a}\", duration = 2, looped = false }} }} }},\n  {{ id = \"plain\", mode = \"hit\", tags = {{ \"y\" }}, files = {{ {{ hash = \"{b}\", duration = 0.5 }} }} }},\n}}\n"
    );
    let a_file = format!("assets/files/{a}");
    let b_file = format!("assets/files/{b}");
    rig.pack(
        "sound",
        &[
            ("assets/sounds.lua", lua.as_str()),
            (a_file.as_str(), "a-audio"),
            (b_file.as_str(), "b-audio"),
        ],
    );
    rig.setting("casting.voice_packs", json!(["sound"]));
    let mut c1 = cue(Anchor::Start, CueKind::Bed, &["x"], &[]);
    c1.level = Some(0.5);
    let mut c2 = cue(Anchor::Start, CueKind::Hit, &["y"], &[]);
    c2.hold = Some(3.0);
    seed_cues(&rig, chapter, vec![c1, c2]);
    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSound, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    // The cue's level wins over the entry's; the entry's hold stands when
    // the cue gives none; looped comes from the chosen file.
    let (one, _) = take_of(&ws, chapter, 1);
    assert_eq!(one.level, 0.5);
    assert_eq!(one.hold, Some(4.0));
    assert!(!one.looped);
    // No cue or entry level is 1.0; the cue's hold wins; the file loops.
    let (two, _) = take_of(&ws, chapter, 2);
    assert_eq!(two.level, 1.0);
    assert_eq!(two.hold, Some(3.0));
    assert!(two.looped);
}
