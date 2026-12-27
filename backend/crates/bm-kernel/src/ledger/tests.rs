use super::*;
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::ChapterId;
use crate::keys::{artifact_key, sha256};
use crate::ops::{Op, OpClass, Target};

fn record(
    contract: &str,
    unit: Unit,
    step: Option<StepId>,
    attempt: u32,
    status: Status,
) -> LogKind {
    LogKind::Artifact {
        record: ArtifactRecord {
            contract: contract.to_owned(),
            version: [1, 0],
            key: artifact_key(contract, 1, &[], sha256(b"impl"), Some(attempt)),
            hash: sha256(format!("{contract}{unit:?}{attempt}").as_bytes()),
            unit,
            step,
            inputs: Vec::new(),
            attempt,
            status,
            implementation: None,
            warnings: Vec::new(),
        },
    }
}

fn a_read() -> LogKind {
    LogKind::Op {
        class: OpClass::Read,
        op: Op::Edit {
            workspace: "mybook".to_owned(),
            target: Target::Settings,
            action: "set".to_owned(),
            payload: serde_json::json!({ "path": "language.target", "value": "" }),
        },
        result: serde_json::json!({ "changed": false }),
    }
}

#[test]
fn a_new_log_is_empty_and_counts_from_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.jsonl");
    let mut ledger = Ledger::open(&path).unwrap();
    assert!(ledger.events().is_empty());
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let event = ledger
        .append(record(
            "ChapterText",
            chapter,
            Some(StepId::DigestPrepare),
            1,
            Status::Accepted,
        ))
        .unwrap();
    assert_eq!(event.seq, 1);
    assert!(event.time > 1_600_000_000);
    let event = ledger.append(a_read()).unwrap();
    assert_eq!(event.seq, 2);
    assert_eq!(ledger.events().len(), 2);
    assert!(path.is_file());
}

#[test]
fn a_log_reopens_with_every_event() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.jsonl");
    let mut ledger = Ledger::open(&path).unwrap();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    ledger
        .append(record(
            "ChapterText",
            chapter,
            Some(StepId::DigestPrepare),
            1,
            Status::Accepted,
        ))
        .unwrap();
    ledger.append(a_read()).unwrap();
    ledger
        .append(record("Cast", Unit::Book, None, 0, Status::Accepted))
        .unwrap();
    let events = ledger.events().to_vec();
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 3);
    drop(ledger);
    let reopened = Ledger::open(&path).unwrap();
    assert_eq!(reopened.events(), events);
}

#[test]
fn latest_is_the_newest_accepted_record_of_a_slot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.jsonl");
    let mut ledger = Ledger::open(&path).unwrap();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let other = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/2"),
    };
    let at = Some(StepId::DigestPrepare);
    ledger
        .append(record("ChapterText", chapter, at, 1, Status::Accepted))
        .unwrap();
    ledger
        .append(record("ChapterText", chapter, at, 2, Status::Rejected))
        .unwrap();
    ledger
        .append(record("ChapterText", other, at, 1, Status::Accepted))
        .unwrap();
    ledger.append(a_read()).unwrap();
    ledger
        .append(record("Cast", Unit::Book, None, 0, Status::Accepted))
        .unwrap();
    let latest = ledger.latest("ChapterText", &chapter, at).unwrap();
    assert_eq!(latest.attempt, 1);
    assert_eq!(latest.status, Status::Accepted);
    assert_eq!(ledger.latest("ChapterText", &other, at).unwrap().attempt, 1);
    assert!(ledger.latest("ChapterText", &chapter, None).is_none());
    assert!(ledger
        .latest("ChapterText", &chapter, Some(StepId::DigestBible))
        .is_none());
    assert!(ledger.latest("Cast", &chapter, None).is_none());
    assert!(ledger.latest("Nothing", &Unit::Book, None).is_none());
    assert_eq!(
        ledger.latest("Cast", &Unit::Book, None).unwrap().contract,
        "Cast"
    );
    ledger
        .append(record("ChapterText", chapter, at, 3, Status::Accepted))
        .unwrap();
    assert_eq!(
        ledger.latest("ChapterText", &chapter, at).unwrap().attempt,
        3
    );
}

#[test]
fn a_cut_last_line_is_skipped_and_a_broken_earlier_line_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.jsonl");
    let mut ledger = Ledger::open(&path).unwrap();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    ledger
        .append(record(
            "ChapterText",
            chapter,
            Some(StepId::DigestPrepare),
            1,
            Status::Accepted,
        ))
        .unwrap();
    let line = serde_json::to_string(&ledger.events()[0]).unwrap();
    drop(ledger);
    fs::write(&path, format!("{line}\n{{\"seq\":2,\"time\":3,\"event\":")).unwrap();
    let ledger = Ledger::open(&path).unwrap();
    assert_eq!(ledger.events().len(), 1);
    let mut again = ledger;
    again.append(a_read()).unwrap();
    drop(again);
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.ends_with('\n'));
    assert_eq!(Ledger::open(&path).unwrap().events().len(), 2);

    fs::write(&path, format!("{{broken\n{line}\n")).unwrap();
    let err = Ledger::open(&path).unwrap_err().to_string();
    assert!(err.contains("ledger.jsonl:1"), "{err}");
    fs::write(&path, format!("{line}\n{line}\n")).unwrap();
    let err = Ledger::open(&path).unwrap_err().to_string();
    assert!(err.contains("follows"), "{err}");
}

#[test]
fn current_is_the_newest_whatever_step_wrote_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&dir.path().join("ledger.jsonl")).unwrap();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    ledger
        .append(record(
            "CrawlResult",
            chapter,
            Some(StepId::CrawlExtract),
            0,
            Status::Accepted,
        ))
        .unwrap();
    ledger
        .append(record(
            "CrawlResult",
            chapter,
            Some(StepId::CrawlClean),
            1,
            Status::Rejected,
        ))
        .unwrap();
    ledger.append(a_read()).unwrap();
    assert_eq!(
        ledger.current("CrawlResult", &chapter).unwrap().step,
        Some(StepId::CrawlExtract)
    );
    assert!(ledger.current("SourceText", &chapter).is_none());
    ledger
        .append(record(
            "CrawlResult",
            chapter,
            Some(StepId::CrawlFetch),
            2,
            Status::Accepted,
        ))
        .unwrap();
    assert_eq!(
        ledger.current("CrawlResult", &chapter).unwrap().step,
        Some(StepId::CrawlFetch)
    );
}

#[test]
fn attempts_and_failures_are_kept_per_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&dir.path().join("ledger.jsonl")).unwrap();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let step = StepId::CrawlClean;
    let key = artifact_key("SourceText", 1, &[], sha256(b"impl"), None);
    let attempt = |n: u32, status| LogKind::Artifact {
        record: ArtifactRecord {
            contract: "SourceText".to_owned(),
            version: [1, 0],
            key,
            hash: sha256(format!("attempt {n}").as_bytes()),
            unit: chapter,
            step: Some(step),
            inputs: Vec::new(),
            attempt: n,
            status,
            implementation: Some(sha256(b"impl")),
            warnings: vec![serde_json::json!({ "code": "odd", "text": "a odd line" })],
        },
    };
    ledger.append(attempt(1, Status::Rejected)).unwrap();
    ledger.append(attempt(2, Status::Rejected)).unwrap();
    assert_eq!(ledger.attempts("SourceText", &chapter, step, &key), 2);
    assert_eq!(
        ledger.attempts("SourceText", &chapter, StepId::CrawlFetch, &key),
        0
    );
    assert!(ledger.failed(&chapter, step, &key).is_none());
    let failure = crate::failure::Failure::new(
        crate::failure::FailureKind::Permanent,
        "budget_spent",
        "2 asks spent",
        step,
        2,
    );
    let text = serde_json::to_string(&ledger.events()[0]).unwrap();
    assert!(text.contains("\"implementation\""), "{text}");
    assert!(text.contains("\"warnings\""), "{text}");
    ledger
        .append(LogKind::Failed {
            failure: failure.clone(),
            unit: chapter,
            key,
        })
        .unwrap();
    assert_eq!(ledger.failed(&chapter, step, &key), Some(&failure));
    ledger.append(attempt(3, Status::Accepted)).unwrap();
    assert!(ledger.failed(&chapter, step, &key).is_none());
    ledger
        .append(LogKind::Verdict {
            unit: chapter,
            step,
            attempt: 3,
            key,
            action: crate::failure::Action::Next,
            code: None,
            why: None,
            by: Some("core/gate".to_owned()),
        })
        .unwrap();
    drop(ledger);
    let reopened = Ledger::open(&dir.path().join("ledger.jsonl")).unwrap();
    assert_eq!(reopened.attempts("SourceText", &chapter, step, &key), 3);
    assert_eq!(reopened.current("SourceText", &chapter).unwrap().attempt, 3);
    let text = fs::read_to_string(dir.path().join("ledger.jsonl")).unwrap();
    let last = text.lines().last().unwrap();
    assert!(last.contains("\"event\":\"verdict\""), "{last}");
    assert!(last.contains("\"by\":\"core/gate\""), "{last}");
    assert!(!last.contains("\"code\""), "{last}");
    // A log written before the two fields existed still opens.
    let old = r#"{"seq":1,"time":3,"kind":{"event":"artifact","contract":"Book","version":[1,0],"key":"0000000000000000000000000000000000000000000000000000000000000000","hash":"0000000000000000000000000000000000000000000000000000000000000000","unit":{"unit":"book"},"step":null,"inputs":[],"attempt":0,"status":"accepted"}}"#;
    let path = dir.path().join("old.jsonl");
    fs::write(&path, format!("{old}\n")).unwrap();
    let record = Ledger::open(&path).unwrap();
    let LogKind::Artifact { record } = &record.events()[0].kind else {
        unreachable!()
    };
    assert_eq!(record.contract, "Book");
    assert_eq!(record.warnings, Vec::<serde_json::Value>::new());
}

#[test]
fn a_job_event_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.jsonl");
    let mut ledger = Ledger::open(&path).unwrap();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let step = StepId::CrawlClean;
    let key = artifact_key("SourceText", 1, &[], sha256(b"impl"), None);
    ledger
        .append(LogKind::Job {
            unit: chapter,
            step,
            key,
            worker: "lan".to_owned(),
            state: JobEvent::Expired,
            why: Some("quiet".to_owned()),
        })
        .unwrap();
    let events = ledger.events().to_vec();
    let text = fs::read_to_string(&path).unwrap();
    let line = text.lines().next().unwrap();
    assert!(line.contains("\"event\":\"job\""), "{line}");
    assert!(line.contains("\"state\":\"expired\""), "{line}");
    drop(ledger);
    let reopened = Ledger::open(&path).unwrap();
    assert_eq!(reopened.events(), events.as_slice());
}

fn redo(from: StepId, units: Vec<Unit>) -> LogKind {
    LogKind::Op {
        class: OpClass::Redo,
        op: Op::Redo {
            workspace: "w".to_owned(),
            from,
            units,
        },
        result: serde_json::json!({}),
    }
}

#[test]
fn a_redo_forgets_what_came_before_it_for_its_units_from_its_step() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&dir.path().join("ledger.jsonl")).unwrap();
    let x = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let y = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/2"),
    };
    let step = StepId::CrawlClean;
    let key = artifact_key("SourceText", 1, &[], sha256(b"impl"), Some(1));
    ledger
        .append(record("SourceText", x, Some(step), 1, Status::Accepted))
        .unwrap();
    ledger
        .append(LogKind::Verdict {
            unit: x,
            step,
            attempt: 1,
            key,
            action: Action::Next,
            code: None,
            why: None,
            by: None,
        })
        .unwrap();
    ledger
        .append(LogKind::Failed {
            failure: Failure::new(FailureKind::Permanent, "x", "y", step, 1),
            unit: x,
            key,
        })
        .unwrap();
    ledger
        .append(record("SourceText", y, Some(step), 1, Status::Accepted))
        .unwrap();
    ledger
        .append(record("Book", Unit::Book, None, 0, Status::Accepted))
        .unwrap();
    ledger.append(redo(step, vec![x])).unwrap();
    assert!(ledger.latest("SourceText", &x, Some(step)).is_none());
    assert!(ledger.current("SourceText", &x).is_none());
    assert_eq!(ledger.attempts("SourceText", &x, step, &key), 0);
    assert!(ledger.failed(&x, step, &key).is_none());
    assert!(ledger.current("SourceText", &y).is_some());
    assert!(ledger.latest("SourceText", &y, Some(step)).is_some());
    assert!(ledger.latest("Book", &Unit::Book, None).is_some());
}

#[test]
fn what_came_after_the_redo_still_counts() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&dir.path().join("ledger.jsonl")).unwrap();
    let x = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let step = StepId::CrawlClean;
    ledger
        .append(record("SourceText", x, Some(step), 1, Status::Accepted))
        .unwrap();
    ledger.append(redo(step, vec![x])).unwrap();
    ledger
        .append(record("SourceText", x, Some(step), 2, Status::Accepted))
        .unwrap();
    assert_eq!(ledger.current("SourceText", &x).unwrap().attempt, 2);
    ledger
        .append(redo(StepId::DigestTranslate, vec![x]))
        .unwrap();
    assert_eq!(ledger.current("SourceText", &x).unwrap().attempt, 2);
}

#[test]
fn held_sees_what_a_redo_forgot() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&dir.path().join("ledger.jsonl")).unwrap();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let step = StepId::CrawlClean;
    ledger
        .append(record(
            "SourceText",
            chapter,
            Some(step),
            1,
            Status::Accepted,
        ))
        .unwrap();
    ledger.append(redo(step, vec![chapter])).unwrap();
    let key = artifact_key("SourceText", 1, &[], sha256(b"impl"), Some(1));
    assert!(ledger.latest("SourceText", &chapter, Some(step)).is_none());
    assert!(ledger.current("SourceText", &chapter).is_none());
    assert!(ledger.failed(&chapter, step, &key).is_none());
    let held = ledger.held("SourceText", &chapter).unwrap();
    assert_eq!(held.contract, "SourceText");
    assert_eq!(held.step, Some(step));
    assert_eq!(held.status, Status::Accepted);
    assert_eq!(held.attempt, 1);
    assert!(ledger.held("Nothing", &chapter).is_none());
}

#[test]
fn a_step_off_the_path_is_not_after() {
    assert!(at_or_after(StepId::CrawlClean, StepId::CrawlClean));
    assert!(at_or_after(StepId::MergeMix, StepId::CrawlClean));
    assert!(!at_or_after(StepId::CrawlFetch, StepId::CrawlClean));
    assert!(!at_or_after(StepId::RenderCast, StepId::CrawlClean));
}

#[test]
fn covers_reaches_a_chapters_parts_and_takes() {
    use crate::ids::{EventId, PartId, TakeId};
    let a = ChapterId::from_url("https://e.com/a");
    let b = ChapterId::from_url("https://e.com/b");
    let chapter = Unit::Chapter { id: a };
    let part = Unit::Part {
        id: PartId { chapter: a, index: 1 },
    };
    let take = Unit::Take {
        id: TakeId::Line {
            chapter: a,
            line: EventId { chapter: a, n: 1 },
        },
    };
    let other_take = Unit::Take {
        id: TakeId::Title { chapter: b },
    };
    assert!(covers(&[chapter], &chapter));
    assert!(covers(&[chapter], &part));
    assert!(covers(&[chapter], &take));
    assert!(covers(&[take], &take));
    assert!(!covers(&[take], &part));
    assert!(!covers(&[take], &chapter));
    assert!(!covers(&[chapter], &other_take));
    assert!(!covers(&[chapter], &Unit::Book));
}
