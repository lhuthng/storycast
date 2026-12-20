use super::*;

#[test]
fn transport_rate_and_timeout_come_back_and_nothing_else_does() {
    let back = [
        FailureKind::Transport,
        FailureKind::Rate,
        FailureKind::Timeout,
    ];
    for kind in back {
        assert!(
            Failure::new(kind, "x", "why", StepId::CrawlFetch, 1).comes_back(),
            "{kind}"
        );
    }
    let stays = [
        FailureKind::Context,
        FailureKind::Content,
        FailureKind::Contract,
        FailureKind::Capability,
        FailureKind::Resource,
        FailureKind::Config,
        FailureKind::Permanent,
    ];
    for kind in stays {
        assert!(
            !Failure::new(kind, "x", "why", StepId::CrawlFetch, 1).comes_back(),
            "{kind}"
        );
    }
}

#[test]
fn every_verdict_reads_and_keeps_what_it_was_given() {
    let next = Verdict::parse(&serde_json::json!({ "action": "next" })).unwrap();
    assert_eq!(
        next,
        Verdict {
            action: Action::Next,
            code: None,
            feedback: None,
            why: None,
            to: None,
            scope: None,
        }
    );
    let retry = Verdict::parse(&serde_json::json!({
        "action": "retry", "code": "too_many", "feedback": "At most three.",
        "why": "lines carry more than three tokens"
    }))
    .unwrap();
    assert_eq!(retry.action, Action::Retry);
    assert_eq!(retry.code.as_deref(), Some("too_many"));
    assert_eq!(retry.feedback.as_deref(), Some("At most three."));
    assert_eq!(
        retry.why.as_deref(),
        Some("lines carry more than three tokens")
    );
    let jump = Verdict::parse(&serde_json::json!({
        "action": "jump", "code": "unknown_speaker", "to": "digest.bible",
        "scope": "chapter"
    }))
    .unwrap();
    assert_eq!(jump.to, Some(StepId::DigestBible));
    assert_eq!(jump.scope, Some(Scope::Chapter));
    let exit = Verdict::parse(&serde_json::json!({ "action": "exit", "code": "budget" })).unwrap();
    assert_eq!(exit.action, Action::Exit);
    // What a gate adds beyond the shape is kept.
    let warned = Verdict::parse(&serde_json::json!({
        "action": "next", "code": "odd", "why": "worth a look"
    }))
    .unwrap();
    assert_eq!(warned.code.as_deref(), Some("odd"));
    assert_eq!(
        serde_json::to_value(&retry).unwrap(),
        serde_json::json!({
            "action": "retry", "code": "too_many", "feedback": "At most three.",
            "why": "lines carry more than three tokens"
        })
    );
}

#[test]
fn a_table_that_is_not_a_verdict_is_refused() {
    for (table, why) in [
        (serde_json::json!("next"), "a gate returns a table"),
        (serde_json::json!({}), "a gate returns a table"),
        (serde_json::json!({ "action": "wait" }), "not \"wait\""),
        (serde_json::json!({ "action": 1 }), "a gate returns a table"),
        (serde_json::json!({ "action": "retry" }), "names its `code`"),
        (serde_json::json!({ "action": "exit" }), "names its `code`"),
        (
            serde_json::json!({ "action": "jump", "code": "x" }),
            "names its `to`",
        ),
        (
            serde_json::json!({ "action": "jump", "to": "digest.nothing" }),
            "is not one",
        ),
        (
            serde_json::json!({ "action": "jump", "to": 3 }),
            "`to` is a step name",
        ),
        (
            serde_json::json!({ "action": "jump", "to": "digest.bible", "scope": "book" }),
            "not \"book\"",
        ),
        (
            serde_json::json!({ "action": "retry", "code": 7 }),
            "`code` is text",
        ),
        (
            serde_json::json!({ "action": "next", "why": ["a"] }),
            "`why` is text",
        ),
    ] {
        let err = Verdict::parse(&table).unwrap_err();
        assert!(err.contains(why), "{table}: {err}");
    }
}

#[test]
fn jump_outranks_retry_and_retry_next() {
    let next = Verdict::parse(&serde_json::json!({ "action": "next" })).unwrap();
    let retry = Verdict::parse(&serde_json::json!({ "action": "retry", "code": "c" })).unwrap();
    let jump =
        Verdict::parse(&serde_json::json!({ "action": "jump", "to": "digest.repair" })).unwrap();
    let exit = Verdict::parse(&serde_json::json!({ "action": "exit", "code": "c" })).unwrap();
    assert!(retry.outranks(&next));
    assert!(jump.outranks(&retry));
    assert!(jump.outranks(&next));
    assert!(!next.outranks(&retry));
    assert!(!retry.outranks(&jump));
    assert!(!retry.outranks(&retry));
    assert!(!exit.outranks(&jump) && !jump.outranks(&exit));
}

#[test]
fn a_failure_says_what_where_and_how_it_routes() {
    let f = Failure::new(
        FailureKind::Rate,
        "http_429",
        "the provider is busy",
        StepId::DigestBible,
        2,
    );
    assert_eq!(
        f.to_string(),
        "rate failure at digest.bible (attempt 2): http_429: the provider is busy"
    );
    assert!(!f.spends_an_ask());
    assert!(!f.stops_the_run());
    let waits = Failure {
        retry_after: Some(30),
        ..f.clone()
    };
    assert_eq!(
        serde_json::to_value(&waits).unwrap()["retry_after"],
        serde_json::json!(30)
    );
    assert!(serde_json::to_value(&f)
        .unwrap()
        .get("retry_after")
        .is_none());
    let back: Failure = serde_json::from_value(serde_json::to_value(&waits).unwrap()).unwrap();
    assert_eq!(back, waits);
    let old: Failure = serde_json::from_value(serde_json::json!({
        "kind": "config", "code": "lua.post", "why": "bad", "blame": "crawl.clean", "attempt": 1
    }))
    .unwrap();
    assert_eq!(old.retry_after, None);
    for kind in [FailureKind::Content, FailureKind::Contract] {
        assert!(Failure::new(kind, "c", "w", StepId::CrawlClean, 1).spends_an_ask());
    }
    for kind in [
        FailureKind::Transport,
        FailureKind::Rate,
        FailureKind::Timeout,
        FailureKind::Context,
        FailureKind::Capability,
        FailureKind::Resource,
        FailureKind::Config,
        FailureKind::Permanent,
    ] {
        let f = Failure::new(kind, "c", "w", StepId::CrawlClean, 1);
        assert!(!f.spends_an_ask(), "{kind:?}");
        assert_eq!(f.stops_the_run(), kind == FailureKind::Config, "{kind:?}");
    }
}
