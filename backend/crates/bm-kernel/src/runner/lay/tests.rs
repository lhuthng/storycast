use super::*;
use crate::testkit::{unit, Rig, PAGE, TEXT, TOC};
use serde_json::json;

#[test]
fn a_clean_step_lays_on_one_contract() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    let (ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap() else {
        panic!("crawl.clean did not lay");
    };
    assert_eq!(laid.writes, "SourceText");
    assert_eq!(laid.contract, Some("CrawlResult"));
    assert_eq!(laid.inputs.len(), 1);
    assert_eq!(
        laid.inputs[0],
        Key::from(ws.ledger().current("CrawlResult", &unit(id)).unwrap().hash)
    );
    assert_eq!(laid.input["title"], "One");
    assert_eq!(laid.artifacts["CrawlResult"]["title"], "One");
    assert!(matches!(laid.act, Act::Program(_)));
    let job = crate::runner::schedule::job(&ws, &pool, &unit(id), 1, StepId::CrawlClean).unwrap();
    assert_eq!(laid.key, job.key.unwrap());
}

#[test]
fn the_crawl_settings_and_the_chapter_are_reads_too() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.crawler(&[("functions/fetch.lua", PAGE), ("functions/toc.lua", TOC)]);
    rig.crawl_to("https://e.com/b");
    let (ws, pool) = rig.open();
    let Laying::Ready(fetch) = lay(&ws, &pool, &unit(id), StepId::CrawlFetch).unwrap() else {
        panic!("crawl.fetch did not lay");
    };
    assert_eq!(fetch.inputs.len(), 2);
    assert_eq!(fetch.contract, None);
    assert!(matches!(fetch.act, Act::Program(_)));
    assert_eq!(fetch.input["crawl"]["site"], "https://e.com/b");
    assert_eq!(fetch.input["chapter"]["id"], id.to_string());
    assert_eq!(fetch.input["chapter"]["title"], "One");
    let Laying::Ready(discover) = lay(&ws, &pool, &Unit::Book, StepId::CrawlDiscover).unwrap()
    else {
        panic!("crawl.discover did not lay");
    };
    assert_eq!(discover.inputs.len(), 1);
    assert_eq!(discover.input["crawl"]["site"], "https://e.com/b");
    rig.setting("crawl.params.delay", json!(2));
    let (ws, pool) = rig.open();
    let Laying::Ready(fetch2) = lay(&ws, &pool, &unit(id), StepId::CrawlFetch).unwrap() else {
        panic!("crawl.fetch did not lay");
    };
    let Laying::Ready(discover2) = lay(&ws, &pool, &Unit::Book, StepId::CrawlDiscover).unwrap()
    else {
        panic!("crawl.discover did not lay");
    };
    assert_ne!(fetch.key, fetch2.key);
    assert_ne!(discover.key, discover2.key);
}

#[test]
fn a_step_without_an_action_or_with_a_missing_input_does_not_lay() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    let (ws, pool) = rig.open();
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::DigestTranslate).unwrap(),
        Laying::Unavailable
    ));
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::CrawlFetch).unwrap(),
        Laying::Unavailable
    ));
    rig.crawler(&[
        ("functions/fetch.lua", PAGE),
        ("functions/extract.lua", TEXT),
    ]);
    rig.crawl_to("https://e.com/b");
    let (ws, pool) = rig.open();
    let missing = ChapterId::from_url("https://e.com/none");
    assert!(matches!(
        lay(&ws, &pool, &unit(missing), StepId::CrawlFetch).unwrap(),
        Laying::Waiting
    ));
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::CrawlExtract).unwrap(),
        Laying::Waiting
    ));
}

#[test]
fn a_chapter_lays_from_the_tree_it_holds_while_a_redo_waits() {
    let rig = Rig::new();
    rig.crawler(&[("functions/fetch.lua", PAGE)]);
    rig.crawl_to("https://e.com/b");
    let id = ChapterId::from_url("https://e.com/1");
    let book = Book {
        title: "Sách".to_owned(),
        source: "https://e.com/b".to_owned(),
        tree: vec![Node {
            id: NodeId::Chapter { id },
            kind: crate::book::NodeKind::Chapter,
            ordinal: 1,
            title: "One".to_owned(),
            url: Some("https://e.com/1".to_owned()),
            chapter: None,
            children: Vec::new(),
        }],
    };
    let (mut ws, _) = rig.open();
    ws.seed(StepId::CrawlDiscover, &Unit::Book, &book).unwrap();
    drop(ws);
    crate::ops::apply(
        rig.root.path(),
        &crate::ops::Op::Redo {
            workspace: "mybook".to_owned(),
            from: StepId::CrawlDiscover,
            units: vec![Unit::Book],
        },
        false,
    )
    .unwrap();
    let (ws, pool) = rig.open();
    assert!(ws
        .ledger()
        .current("Book", &Unit::Book)
        .unwrap()
        .step
        .is_none());
    let Laying::Ready(fetch) = lay(&ws, &pool, &unit(id), StepId::CrawlFetch).unwrap() else {
        panic!("crawl.fetch did not lay from the held tree");
    };
    assert_eq!(fetch.input["chapter"]["title"], "One");
}

#[test]
fn records_without_the_model_plan_key_slot_stay_current() {
    let rig = Rig::new();
    rig.provider_at("http://127.0.0.1:1/v1");
    for language in ["en", "vi"] {
        let adapter = rig
            .root
            .path()
            .join("origins")
            .join("adapters")
            .join(language);
        std::fs::create_dir_all(&adapter).unwrap();
        std::fs::write(
            adapter.join("manifest.lua"),
            format!("return {{ name = \"{language}\", functions = {{}} }}\n"),
        )
        .unwrap();
    }
    rig.function("translate", crate::testkit::TRANSLATE);
    rig.setting("language.target", json!("en"));
    let id = rig.seed_source("Câu một.");
    let (ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(id), StepId::DigestTranslate).unwrap() else {
        panic!("translate did not lay");
    };
    let slot = laid.model_slot.expect("model steps carry the plan key");
    let mut inputs = laid.inputs.clone();
    inputs.remove(slot);
    let record = crate::ledger::ArtifactRecord {
        contract: laid.writes.to_owned(),
        version: crate::contracts::version(laid.writes).unwrap(),
        key: Key::from(sha256(b"old-key")),
        hash: sha256(b"old"),
        unit: unit(id),
        step: Some(StepId::DigestTranslate),
        inputs,
        attempt: 1,
        status: crate::ledger::Status::Accepted,
        implementation: Some(laid.implementation),
        warnings: Vec::new(),
    };
    assert!(record_current(&ws, StepId::DigestTranslate, &record, &laid));
}
