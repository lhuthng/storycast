use super::*;
use bm_protocol::{ChapterRef, LogSource};
use serde_json::json;
use std::time::Duration;

fn base(level: LogLevel, message: &str) -> LogRecord {
    LogRecord {
        seq: 0,
        ts: String::new(),
        level,
        source: LogSource::Worker,
        worker_id: None,
        worker_alias: None,
        conductor_id: None,
        chapter: None,
        step: None,
        unit: None,
        kind: "event".to_owned(),
        message: message.to_owned(),
        meta: json!({}),
    }
}

#[test]
fn ring_evicts_oldest_and_seq_is_monotonic() {
    let dir = tempfile::tempdir().unwrap();
    let bus = LogBus::with_limits(dir.path().join("log.ndjson"), 3, 1024 * 1024, 2).unwrap();
    for i in 0..5 {
        let emitted = bus.emit(base(LogLevel::Info, &format!("m{i}")));
        assert_eq!(emitted.seq, i + 1);
        assert!(!emitted.ts.is_empty());
    }
    assert_eq!(bus.latest_seq(), 5);
    let all = bus.query(&LogFilter::default());
    assert_eq!(all.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![3, 4, 5]);
}

#[test]
fn query_filters_each_field_and_limit() {
    let bus = LogBus::in_memory();

    let mut a = base(LogLevel::Debug, "a");
    a.chapter = Some(ChapterRef {
        id: "ch1".to_owned(),
        ordinal: Some(1),
        title: None,
    });
    a.worker_id = Some("w1".to_owned());
    a.conductor_id = Some("ind1".to_owned());
    bus.emit(a);

    let mut b = base(LogLevel::Info, "b");
    b.chapter = Some(ChapterRef {
        id: "ch2".to_owned(),
        ordinal: Some(2),
        title: None,
    });
    b.worker_id = Some("w2".to_owned());
    b.conductor_id = Some("ind1".to_owned());
    bus.emit(b);

    let mut c = base(LogLevel::Error, "c");
    c.chapter = Some(ChapterRef {
        id: "ch1".to_owned(),
        ordinal: Some(1),
        title: None,
    });
    c.worker_id = Some("w1".to_owned());
    c.conductor_id = Some("ind2".to_owned());
    bus.emit(c);

    let by_level = bus.query(&LogFilter {
        min_level: Some(LogLevel::Warn),
        ..Default::default()
    });
    assert_eq!(by_level.len(), 1);
    assert_eq!(by_level[0].message, "c");

    assert_eq!(
        bus.query(&LogFilter {
            chapter_id: Some("ch1".to_owned()),
            ..Default::default()
        })
        .len(),
        2
    );
    assert_eq!(
        bus.query(&LogFilter {
            worker_id: Some("w2".to_owned()),
            ..Default::default()
        })
        .len(),
        1
    );
    assert_eq!(
        bus.query(&LogFilter {
            conductor_id: Some("ind1".to_owned()),
            ..Default::default()
        })
        .len(),
        2
    );
    assert_eq!(
        bus.query(&LogFilter {
            after_seq: Some(1),
            ..Default::default()
        })
        .len(),
        2
    );
    assert_eq!(
        bus.query(&LogFilter {
            limit: Some(2),
            ..Default::default()
        })
        .len(),
        2
    );

    let combined = bus.query(&LogFilter {
        chapter_id: Some("ch1".to_owned()),
        worker_id: Some("w1".to_owned()),
        conductor_id: Some("ind2".to_owned()),
        after_seq: Some(1),
        ..Default::default()
    });
    assert_eq!(combined.len(), 1);
    assert_eq!(combined[0].message, "c");
}

#[test]
fn subscribers_receive_live_records_and_prune_disconnected() {
    let bus = LogBus::in_memory();
    let rx = bus.subscribe();
    let dead = bus.subscribe();
    drop(dead);

    let emitted = bus.emit(base(LogLevel::Info, "live"));
    assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), emitted);
    assert_eq!(bus.lock().subscribers.len(), 1);

    let rx2 = bus.subscribe();
    let second = bus.emit(base(LogLevel::Warn, "after"));
    assert_eq!(rx2.recv_timeout(Duration::from_secs(1)).unwrap(), second);
}

#[test]
fn ndjson_file_rotates_and_stays_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("logs").join("bus.ndjson");
    let bus = LogBus::with_limits(path.clone(), 100, 400, 3).unwrap();
    for i in 0..40 {
        bus.emit(base(LogLevel::Info, &format!("message number {i}")));
    }

    let files: Vec<PathBuf> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 3, "expected current + 2 rotated: {files:?}");
    assert!(path.exists());
    assert!(rotated_path(&path, 1).exists());
    assert!(rotated_path(&path, 2).exists());
    assert!(!rotated_path(&path, 3).exists());

    for file in &files {
        let size = fs::metadata(file).unwrap().len();
        assert!(size <= 400, "{} is {size} bytes", file.display());
        let text = fs::read_to_string(file).unwrap();
        for line in text.lines() {
            let parsed: LogRecord = serde_json::from_str(line).unwrap();
            assert!(!parsed.ts.is_empty());
            assert!(parsed.seq >= 1);
        }
    }
}

#[test]
fn format_human_is_clean_and_omits_missing_context() {
    let mut rec = base(LogLevel::Info, "message");
    rec.worker_alias = Some("thang".to_owned());
    rec.chapter = Some(ChapterRef {
        id: "ch22".to_owned(),
        ordinal: Some(22),
        title: None,
    });
    rec.step = Some("render.speak".to_owned());
    assert_eq!(
        format_human(&rec),
        "[info @thang] Ch 22 · render.speak: message"
    );

    let bare = base(LogLevel::Warn, "just a warning");
    assert_eq!(format_human(&bare), "[warn] just a warning");

    let mut chapter_only = base(LogLevel::Error, "boom");
    chapter_only.chapter = Some(ChapterRef {
        id: "ch7".to_owned(),
        ordinal: Some(7),
        title: None,
    });
    assert_eq!(format_human(&chapter_only), "[error] Ch 7: boom");

    let mut step_only = base(LogLevel::Debug, "trace");
    step_only.step = Some("crawl.discover".to_owned());
    assert_eq!(format_human(&step_only), "[debug] crawl.discover: trace");
}

#[test]
fn pin_failure_tail_truncates_on_char_boundary_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path());

    let tail = "héllo wörld — failure tail";
    let max = 15;
    let blob = pin_failure_tail(&store, tail, max).unwrap();
    assert_eq!(blob.kind, BlobKind::Text);
    let bytes = store.get(BlobKind::Text, &blob.hash).unwrap();
    assert!(bytes.len() <= max);
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(tail.ends_with(&text));
    assert_eq!(blob.size, bytes.len() as u64);

    let short = pin_failure_tail(&store, "ok", 100).unwrap();
    assert_eq!(store.get(BlobKind::Text, &short.hash).unwrap(), b"ok");
}
