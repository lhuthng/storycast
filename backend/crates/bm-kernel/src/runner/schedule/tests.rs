use super::*;
use crate::contracts::ChapterAudio;
use crate::runner::schedule;
use crate::ids::{ChapterId, Unit};
use crate::steps::Stage;
use crate::store::BlobKind;
use crate::testkit::Rig;
use crate::workspace::Workspace;

fn chapters(rig: &Rig, count: usize) -> Vec<ChapterId> {
    (1..=count)
        .map(|i| rig.chapter(&format!("https://e.com/{i}"), &format!("Ch{i}"), "Text."))
        .collect()
}

fn mark_mixed(ws: &mut Workspace, id: ChapterId) {
    let audio = ws.store().put(BlobKind::Audio, b"mixed").unwrap();
    let value = ChapterAudio {
        chapter: id,
        audio,
        format: "mp3".to_owned(),
        duration: 1.0,
    };
    ws.seed(StepId::MergeMix, &Unit::Chapter { id }, &value)
        .unwrap();
}

fn has_ordinal(plan: &Plan, ordinal: u32) -> bool {
    plan.jobs.iter().any(|job| job.ordinal == ordinal)
}

#[test]
fn settings_range_bounds_chapters_and_jobs_by_reading_order() {
    let rig = Rig::new();
    let ids = chapters(&rig, 5);
    rig.setting("range", json!({ "first": 2, "last": 4 }));
    let (ws, chain) = rig.open();
    let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
    assert_eq!(plan.chapters, ids[1..4]);
    assert_eq!(plan.first_ordinal, 2);
    assert_eq!(plan.jobs.len(), 9);
    assert!(plan.jobs.iter().all(|job| (2..=4).contains(&job.ordinal)));
    assert!(!has_ordinal(&plan, 1));
    assert!(!has_ordinal(&plan, 5));

    // String chapter places resolve the same as numbers.
    rig.setting("range", json!({ "first": "2", "last": "4" }));
    let (ws, chain) = rig.open();
    let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
    assert_eq!(plan.chapters, ids[1..4]);

    // Explicit first/last narrows the settings range further.
    let plan = schedule::plan(&ws, &chain, Some("3"), Some("5"), StepId::CrawlClean).unwrap();
    assert_eq!(plan.chapters, ids[2..4]);
    assert_eq!(plan.first_ordinal, 3);
    assert!(plan.jobs.iter().all(|job| (3..=4).contains(&job.ordinal)));

    // An empty intersection schedules no chapter.
    let plan = schedule::plan(&ws, &chain, Some("1"), Some("1"), StepId::CrawlClean).unwrap();
    assert!(plan.chapters.is_empty());
    assert!(plan.jobs.is_empty());
}

#[test]
fn max_ahead_blocks_gated_steps_past_the_mixed_watermark() {
    let rig = Rig::new();
    let ids = chapters(&rig, 12);
    let (mut ws, chain) = rig.open();

    let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
    for ordinal in 1..=5 {
        assert!(has_ordinal(&plan, ordinal), "chapter {ordinal} should gate open");
    }
    assert!(!has_ordinal(&plan, 6));
    assert!(!has_ordinal(&plan, 10));

    // Render and merge jobs stay listed; only crawl and digest are gated.
    let full = schedule::plan(&ws, &chain, None, None, StepId::MergeMix).unwrap();
    let chapter6: Vec<_> = full.jobs.iter().filter(|job| job.ordinal == 6).collect();
    assert!(!chapter6.is_empty());
    assert!(chapter6.iter().all(|job| !matches!(
        job.step,
        StepId::CrawlFetch | StepId::CrawlExtract | StepId::CrawlClean
    ) && job.step.stage() != Stage::Digest));

    // Chapter 6 opens once chapter 1 is mixed.
    mark_mixed(&mut ws, ids[0]);
    let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
    assert!(has_ordinal(&plan, 6));
    assert!(!has_ordinal(&plan, 7));
    assert!(!has_ordinal(&plan, 10));

    // Chapter 10 opens once chapters 1..=5 are all mixed.
    for id in &ids[1..5] {
        mark_mixed(&mut ws, *id);
    }
    let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
    assert!(has_ordinal(&plan, 10));
    assert!(!has_ordinal(&plan, 11));
}

#[test]
fn max_ahead_null_or_zero_is_unlimited() {
    let rig = Rig::new();
    chapters(&rig, 12);
    for value in [json!(null), json!(0)] {
        rig.setting("crawl.max_ahead", value);
        let (ws, chain) = rig.open();
        let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
        for ordinal in 1..=12 {
            assert!(has_ordinal(&plan, ordinal), "chapter {ordinal} should run");
        }
    }
}

#[test]
fn retrying_one_named_chapter_bypasses_crawl_ahead() {
    let rig = Rig::new();
    let ids = chapters(&rig, 12);
    rig.setting("crawl.max_ahead", json!(1));
    let (ws, chain) = rig.open();
    let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
    assert!(!has_ordinal(&plan, 6));

    let target = ids[5];
    let plan = schedule::plan_retry(&ws, &chain, Some(&target.to_string()), StepId::CrawlClean)
        .unwrap();
    assert_eq!(plan.chapters, [target]);
    assert_eq!(plan.first_ordinal, 6);
    assert!(has_ordinal(&plan, 6));
}
