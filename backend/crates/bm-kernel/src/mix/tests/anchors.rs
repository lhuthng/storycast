use super::*;

#[test]
fn cue_times_resolve_line_edges_and_take_marks_on_the_delivered_clock() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(
        chapter,
        2,
        vec![
            cue(
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Edge(Edge::Start),
                },
                CueKind::Hit,
                None,
            ),
            cue(
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Offset(4),
                },
                CueKind::Hit,
                None,
            ),
            cue(
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Edge(Edge::End),
                },
                CueKind::Hit,
                None,
            ),
            cue(
                Anchor::Line {
                    line: l2,
                    pos: LinePos::Offset(2),
                },
                CueKind::Hit,
                None,
            ),
        ],
    );
    let mut takes = vec![
        speech_take(TakeId::Line { chapter, line: l1 }, 2.0),
        speech_take(TakeId::Line { chapter, line: l2 }, 1.0),
    ];
    takes[0].marks = [(2, 0.5)].into_iter().collect();
    takes[1].marks = [(4, 0.4)].into_iter().collect();
    let sounds: Vec<SoundTake> = (1..=4).map(|n| sound_take(chapter, n, 0.1)).collect();
    let plan = plan_with(Some(json!({ "speed": 2.0 })), &script, &takes, &sounds);
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(close(plan.speech[0].start, 0.0));
    assert!(close(end_of(&plan.speech[0]), 1.0));
    assert!(close(plan.speech[1].start, 1.15));
    assert!(close(plan.cues[0].start, 0.0));
    assert!(close(plan.cues[1].start, 0.25));
    assert!(close(plan.cues[2].start, 1.0));
    assert!(close(plan.cues[3].start, 1.35));
}

#[test]
fn hits_at_line_start_or_mid_line_stay_full_and_cut_on_a_later_line() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let takes = vec![
        speech_take(TakeId::Line { chapter, line: l1 }, 1.0),
        speech_take(TakeId::Line { chapter, line: l2 }, 1.0),
    ];
    let sounds = vec![sound_take(chapter, 1, 5.0)];

    let at_start = make_script(
        chapter,
        2,
        vec![cue(
            Anchor::Line {
                line: l1,
                pos: LinePos::Edge(Edge::Start),
            },
            CueKind::Hit,
            None,
        )],
    );
    let plan = plan_with(
        Some(json!({ "speed": 1.0 })),
        &at_start,
        &takes,
        &sounds,
    );
    let hit = &plan.cues[0];
    assert!(
        hit.graph
            .contains("volume=volume='if(lt(t,1.300000),1.600000,0.160000)':eval=frame"),
        "{}",
        hit.graph
    );
    assert!(
        !hit.graph.contains("if(lt(t,0.000000)"),
        "{}",
        hit.graph
    );

    let mut marked = takes.clone();
    marked[0].marks = [(1, 0.5)].into_iter().collect();
    let mid = make_script(
        chapter,
        2,
        vec![cue(
            Anchor::Line {
                line: l1,
                pos: LinePos::Offset(4),
            },
            CueKind::Hit,
            None,
        )],
    );
    let plan = plan_with(Some(json!({ "speed": 1.0 })), &mid, &marked, &sounds);
    let hit = &plan.cues[0];
    assert!(
        hit.graph
            .contains("volume=volume='if(lt(t,0.800000),1.600000,0.160000)':eval=frame"),
        "{}",
        hit.graph
    );
    assert!(
        !hit.graph.contains("if(lt(t,0.000000)"),
        "{}",
        hit.graph
    );

    let last = make_script(
        chapter,
        2,
        vec![cue(
            Anchor::Line {
                line: l2,
                pos: LinePos::Edge(Edge::Start),
            },
            CueKind::Hit,
            None,
        )],
    );
    let plan = plan_with(Some(json!({ "speed": 1.0 })), &last, &takes, &sounds);
    let hit = &plan.cues[0];
    assert!(!hit.graph.contains("if(lt("), "{}", hit.graph);
    assert!(hit.graph.contains("volume=1.600000"), "{}", hit.graph);
}
