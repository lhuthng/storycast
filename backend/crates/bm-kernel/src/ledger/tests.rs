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
