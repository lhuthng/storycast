use super::*;
use serde_json::json;

fn record(seq: u64, level: LogLevel) -> LogRecord {
    LogRecord {
        seq,
        ts: "2026-01-01T00:00:00Z".to_owned(),
        level,
        source: LogSource::Worker,
        worker_id: Some("w1".to_owned()),
        worker_alias: Some("alpha".to_owned()),
        conductor_id: Some("cond".to_owned()),
        chapter: Some(ChapterRef {
            id: "ch1".to_owned(),
            ordinal: Some(1),
            title: Some("Opening".to_owned()),
        }),
        step: Some("render.speak".to_owned()),
        unit: Some("u1".to_owned()),
        kind: "progress".to_owned(),
        message: "done".to_owned(),
        meta: json!({ "pct": 50 }),
    }
}

#[test]
fn log_record_round_trip() {
    let rec = record(7, LogLevel::Warn);
    let text = serde_json::to_string(&rec).unwrap();
    let back: LogRecord = serde_json::from_str(&text).unwrap();
    assert_eq!(back, rec);
}

#[test]
fn log_record_omits_absent_options_and_defaults_meta() {
    let rec = LogRecord {
        seq: 1,
        ts: "t".to_owned(),
        level: LogLevel::Info,
        source: LogSource::System,
        worker_id: None,
        worker_alias: None,
        conductor_id: None,
        chapter: None,
        step: None,
        unit: None,
        kind: "boot".to_owned(),
        message: "ok".to_owned(),
        meta: Value::Null,
    };
    let json = serde_json::to_value(&rec).unwrap();
    assert!(json.get("worker_id").is_none());
    assert!(json.get("chapter").is_none());
    assert!(json["level"] == "info");
    assert!(json["source"] == "system");

    let parsed: LogRecord = serde_json::from_value(json!({
        "seq": 1,
        "ts": "t",
        "level": "error",
        "source": "conductor",
        "kind": "boot",
        "message": "boom"
    }))
    .unwrap();
    assert_eq!(parsed.meta, Value::Null);
    assert_eq!(parsed.level, LogLevel::Error);
}

#[test]
fn log_levels_are_ordered() {
    assert!(LogLevel::Debug < LogLevel::Info);
    assert!(LogLevel::Info < LogLevel::Warn);
    assert!(LogLevel::Warn < LogLevel::Error);
}

#[test]
fn empty_filter_matches_everything() {
    assert!(LogFilter::default().matches(&record(1, LogLevel::Debug)));
}

#[test]
fn filter_checks_each_field() {
    let rec = record(10, LogLevel::Warn);

    assert!(LogFilter {
        min_level: Some(LogLevel::Warn),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        min_level: Some(LogLevel::Error),
        ..Default::default()
    }
    .matches(&rec));

    assert!(LogFilter {
        chapter_id: Some("ch1".to_owned()),
        step: Some("render.speak".to_owned()),
        unit: Some("u1".to_owned()),
        worker_id: Some("w1".to_owned()),
        conductor_id: Some("cond".to_owned()),
        after_seq: Some(9),
        limit: Some(5),
        ..Default::default()
    }
    .matches(&rec));

    assert!(!LogFilter {
        chapter_id: Some("ch2".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        step: Some("other".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        unit: Some("u2".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        worker_id: Some("w2".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        conductor_id: Some("other".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        after_seq: Some(10),
        ..Default::default()
    }
    .matches(&rec));
}

#[test]
fn filter_rejects_records_missing_optional_context() {
    let rec = LogRecord {
        seq: 1,
        ts: "t".to_owned(),
        level: LogLevel::Info,
        source: LogSource::System,
        worker_id: None,
        worker_alias: None,
        conductor_id: None,
        chapter: None,
        step: None,
        unit: None,
        kind: "k".to_owned(),
        message: "m".to_owned(),
        meta: Value::Null,
    };
    assert!(!LogFilter {
        chapter_id: Some("ch1".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        step: Some("s".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        unit: Some("u".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        worker_id: Some("w1".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
    assert!(!LogFilter {
        conductor_id: Some("cond".to_owned()),
        ..Default::default()
    }
    .matches(&rec));
}
