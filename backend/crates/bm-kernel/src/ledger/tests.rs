use super::*;
use crate::ids::ChapterId;
use crate::keys::{artifact_key, sha256};
use crate::ops::Target;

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
            by: Some("core:core/gate".to_owned()),
        })
        .unwrap();
    drop(ledger);
    let reopened = Ledger::open(&dir.path().join("ledger.jsonl")).unwrap();
    assert_eq!(reopened.attempts("SourceText", &chapter, step, &key), 3);
    assert_eq!(reopened.current("SourceText", &chapter).unwrap().attempt, 3);
    let text = fs::read_to_string(dir.path().join("ledger.jsonl")).unwrap();
    let last = text.lines().last().unwrap();
    assert!(last.contains("\"event\":\"verdict\""), "{last}");
    assert!(last.contains("\"by\":\"core:core/gate\""), "{last}");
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
