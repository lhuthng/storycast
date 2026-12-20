use super::*;
use crate::contracts::{fits, version};
use serde_json::Value;

#[test]
fn every_step_has_its_row_and_the_row_names_the_step() {
    for step in StepId::ALL {
        let row = decl(step);
        assert_eq!(row.step, step);
        assert!(row.version >= 1);
        for read in row.reads {
            assert!(fits(read, &Value::Null).is_err(), "{read}");
        }
        if let Some(writes) = row.writes {
            assert!(fits(writes, &Value::Null).is_err(), "{writes}");
            assert_eq!(version(writes).unwrap(), [1, 0]);
        }
    }
}

#[test]
fn the_rows_follow_the_table_of_the_spec() {
    let reads = |step: StepId| -> Vec<&'static str> { decl(step).reads.to_vec() };
    assert_eq!(reads(StepId::CrawlClean), ["CrawlResult"]);
    assert_eq!(decl(StepId::CrawlClean).writes, Some("SourceText"));
    assert_eq!(decl(StepId::CrawlDiscover).writes, Some("Book"));
    assert!(reads(StepId::CrawlFetch).is_empty());
    assert_eq!(reads(StepId::CrawlExtract), ["RawPage"]);
    assert_eq!(
        reads(StepId::DigestRepair),
        ["SourceText", "TranslatedText"]
    );
    assert_eq!(
        reads(StepId::DigestStaging),
        ["PreparedPart", "Attribution"]
    );
    assert_eq!(reads(StepId::DigestAssemble), ["PreparedPart", "SoundCues"]);
    assert_eq!(reads(StepId::RenderLines), ["Script", "Cast"]);
    assert_eq!(decl(StepId::MergeMix).writes, Some("ChapterAudio"));
    // The bible's contract comes with the slice that builds the bible step.
    assert!(decl(StepId::DigestBible).writes.is_none());
}

#[test]
fn in_this_build_only_crawl_clean_runs() {
    for step in StepId::ALL {
        assert_eq!(
            decl(step).op,
            (step == StepId::CrawlClean).then_some(KernelOp::Clean),
            "{step}"
        );
    }
}

#[test]
fn the_crawl_steps_say_what_they_read_beside_artifacts() {
    assert_eq!(decl(StepId::CrawlDiscover).live, Live::Crawl);
    assert_eq!(decl(StepId::CrawlFetch).live, Live::CrawlAndChapter);
    assert_eq!(decl(StepId::CrawlExtract).live, Live::Nothing);
    for step in StepId::ALL {
        if !matches!(step, StepId::CrawlDiscover | StepId::CrawlFetch) {
            assert_eq!(decl(step).live, Live::Nothing, "{step}");
        }
    }
}

#[test]
fn a_contract_that_is_not_named_is_an_error() {
    assert_eq!(
        fits("SourceText", &serde_json::json!({})).unwrap_err(),
        "not a SourceText: missing field `chapter`"
    );
    assert_eq!(
        fits("Nothing", &Value::Null).unwrap_err(),
        "no contract is named \"Nothing\""
    );
    assert_eq!(
        version("Nothing").unwrap_err(),
        "no contract is named \"Nothing\""
    );
    assert_eq!(version("Book").unwrap(), [1, 0]);
}
