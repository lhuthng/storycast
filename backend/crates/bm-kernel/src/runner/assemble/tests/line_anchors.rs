use super::*;

use crate::contracts::{Anchor, Cue, CueKind, LinePos};

#[test]
fn assemble_copies_line_anchored_sound_cues_with_their_offsets() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "Hello.");
    let hash = crate::keys::sha256(b"clip");
    let lua = format!(
        "return {{ {{ id = \"forest\", mode = \"bed\", tags = {{ \"forest\" }}, files = {{ {{ hash = \"{hash}\", duration = 1 }} }} }} }}\n"
    );
    rig.pack("sound", &[("assets/sounds.lua", lua.as_str())]);
    rig.setting("sound.packs", json!(["sound"]));
    let e1 = event(chapter, 1);
    let p1 = part(chapter, 1);
    let prepared = PreparedPart {
        id: p1,
        start: 0,
        end: 6,
        events: vec![event_of(chapter, 1, EventType::Narration, "Hello.")],
    };
    let staged = StagedPart {
        part: p1,
        lines: vec![line(e1, vec![e1], Speaker::Narrator, "Hello.")],
        dropped: Vec::new(),
    };
    let cue = Cue {
        anchor: Anchor::Line {
            line: e1,
            pos: LinePos::Offset(4),
        },
        kind: CueKind::Bed,
        tags: vec!["forest".to_owned()],
        negative_tags: Vec::new(),
        hold: None,
        level: None,
    };
    seed_pair(&rig, &prepared, &staged);
    {
        let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
        ws.seed(
            StepId::DigestSound,
            &unit(chapter),
            &SoundCues {
                chapter,
                cues: vec![cue.clone()],
            },
        )
        .unwrap();
    }
    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::DigestAssemble, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    let script: Script = ws
        .get(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert_eq!(script.cues, [cue]);
}
