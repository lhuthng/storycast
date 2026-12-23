use super::*;

fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Crawl => "crawl",
        Stage::Digest => "digest",
        Stage::Render => "render",
        Stage::Merge => "merge",
    }
}

#[test]
fn there_are_eighteen_steps_and_their_names_round_trip() {
    assert_eq!(StepId::ALL.len(), 18);
    for step in StepId::ALL {
        assert_eq!(step.name().parse::<StepId>().unwrap(), step);
        assert!(step
            .name()
            .starts_with(&format!("{}.", stage_name(step.stage()))));
    }
    assert!("digest.nothing".parse::<StepId>().is_err());
}

#[test]
fn every_step_has_the_kind_and_hooks_of_the_spec() {
    assert_eq!(kind(StepId::CrawlFetch), Kind::Script);
    assert_eq!(kind(StepId::MergeMix), Kind::Op);
    assert_eq!(
        hooks(StepId::MergeMix),
        &[Hook::Pre, Hook::Effect, Hook::Post, Hook::Gate]
    );
    assert_eq!(kind(StepId::RenderSpeak), Kind::Driver);
    assert_eq!(kind(StepId::DigestBible), Kind::Model);
    assert_eq!(hooks(StepId::CrawlFetch), &[Hook::Post, Hook::Gate]);
    assert_eq!(
        hooks(StepId::CrawlClean),
        &[Hook::Pre, Hook::Post, Hook::Gate]
    );
    assert_eq!(
        hooks(StepId::RenderSpeak),
        &[Hook::Pre, Hook::Request, Hook::Post, Hook::Gate]
    );
    assert_eq!(
        hooks(StepId::DigestBible),
        &[
            Hook::Pre,
            Hook::Prompt,
            Hook::Request,
            Hook::Post,
            Hook::Gate
        ]
    );
    assert_eq!(kind(StepId::CrawlDiscover), Kind::Script);
    assert_eq!(kind(StepId::DigestTranslate), Kind::Model);
    assert_eq!(kind(StepId::RenderCast), Kind::Op);
}

#[test]
fn the_next_edges_follow_the_diagram() {
    let mut at = StepId::CrawlFetch;
    for step in [
        StepId::CrawlExtract,
        StepId::CrawlClean,
        StepId::DigestTranslate,
        StepId::DigestRepair,
        StepId::DigestJudge,
        StepId::DigestPrepare,
        StepId::DigestBible,
        StepId::DigestAttribution,
        StepId::DigestStaging,
        StepId::DigestSound,
        StepId::DigestAssemble,
        StepId::RenderLines,
        StepId::RenderSpeak,
        StepId::RenderSound,
        StepId::MergeMix,
    ] {
        at = next(at).unwrap();
        assert_eq!(at, step);
    }
    assert_eq!(next(StepId::MergeMix), None);
    assert_eq!(next(StepId::CrawlDiscover), None);
    assert_eq!(next(StepId::RenderCast), None);
}

#[test]
fn the_jump_table_is_the_one_in_the_spec() {
    let staging = jumps(StepId::DigestStaging);
    assert_eq!(staging.len(), 2);
    assert_eq!(staging[0].to, StepId::DigestAttribution);
    assert_eq!(staging[0].scope, Scope::Part);
    assert_eq!(staging[1].to, StepId::DigestRepair);
    assert_eq!(staging[1].scope, Scope::Chapter);
    let attribution = jumps(StepId::DigestAttribution);
    assert_eq!(attribution.len(), 2);
    assert_eq!(attribution[0].to, StepId::DigestBible);
    assert_eq!(attribution[1].to, StepId::DigestRepair);
    assert_eq!(jumps(StepId::DigestJudge)[0].to, StepId::DigestRepair);
    for step in StepId::ALL {
        for jump in jumps(step) {
            assert_eq!(jump.from, step);
            assert_eq!(jump.times, 1);
        }
    }
    assert!(jumps(StepId::DigestBible).is_empty());
    assert!(jumps(StepId::RenderLines).is_empty());
}
