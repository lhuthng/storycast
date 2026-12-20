//! The eighteen steps as data: what each reads, what it writes and which
//! kernel op runs it (spec §4).

use crate::steps::StepId;

/// The kernel ops. A step whose action is a kernel callback names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelOp {
    Clean,
}

/// What a step reads that no step wrote (spec §4): the `crawl` section of
/// the settings, and the chapter's node in the Book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    Nothing,
    Crawl,
    CrawlAndChapter,
}

/// One node of the chain.
pub struct Decl {
    pub step: StepId,
    /// The contracts the step reads.
    pub reads: &'static [&'static str],
    /// What it reads that no step wrote.
    pub live: Live,
    /// What the step writes; `None` where its contract is not built yet.
    pub writes: Option<&'static str>,
    /// The kernel op that runs the step in this build.
    pub op: Option<KernelOp>,
    /// Bumped when the step's own action changes, so that its artifacts re-key.
    pub version: u32,
}

static CRAWL_DISCOVER: Decl = Decl {
    step: StepId::CrawlDiscover,
    reads: &[],
    live: Live::Crawl,
    writes: Some("Book"),
    op: None,
    version: 1,
};

static CRAWL_FETCH: Decl = Decl {
    step: StepId::CrawlFetch,
    reads: &[],
    live: Live::CrawlAndChapter,
    writes: Some("RawPage"),
    op: None,
    version: 1,
};

static CRAWL_EXTRACT: Decl = Decl {
    step: StepId::CrawlExtract,
    reads: &["RawPage"],
    live: Live::Nothing,
    writes: Some("CrawlResult"),
    op: None,
    version: 1,
};

static CRAWL_CLEAN: Decl = Decl {
    step: StepId::CrawlClean,
    reads: &["CrawlResult"],
    live: Live::Nothing,
    writes: Some("SourceText"),
    op: Some(KernelOp::Clean),
    version: 1,
};

static DIGEST_TRANSLATE: Decl = Decl {
    step: StepId::DigestTranslate,
    reads: &["SourceText"],
    live: Live::Nothing,
    writes: Some("TranslatedText"),
    op: None,
    version: 1,
};

static DIGEST_REPAIR: Decl = Decl {
    step: StepId::DigestRepair,
    // The source text, or the translation when there is one.
    reads: &["SourceText", "TranslatedText"],
    live: Live::Nothing,
    writes: Some("ChapterText"),
    op: None,
    version: 1,
};

static DIGEST_JUDGE: Decl = Decl {
    step: StepId::DigestJudge,
    reads: &["ChapterText"],
    live: Live::Nothing,
    writes: Some("Judgment"),
    op: None,
    version: 1,
};

static DIGEST_PREPARE: Decl = Decl {
    step: StepId::DigestPrepare,
    reads: &["ChapterText"],
    live: Live::Nothing,
    writes: Some("PreparedPart"),
    op: None,
    version: 1,
};

static DIGEST_BIBLE: Decl = Decl {
    step: StepId::DigestBible,
    reads: &["PreparedPart"],
    live: Live::Nothing,
    writes: None,
    op: None,
    version: 1,
};

static DIGEST_ATTRIBUTION: Decl = Decl {
    step: StepId::DigestAttribution,
    reads: &["PreparedPart"],
    live: Live::Nothing,
    writes: Some("Attribution"),
    op: None,
    version: 1,
};

static DIGEST_STAGING: Decl = Decl {
    step: StepId::DigestStaging,
    reads: &["PreparedPart", "Attribution"],
    live: Live::Nothing,
    writes: Some("StagedPart"),
    op: None,
    version: 1,
};

static DIGEST_SOUND: Decl = Decl {
    step: StepId::DigestSound,
    reads: &["StagedPart"],
    live: Live::Nothing,
    writes: Some("SoundCues"),
    op: None,
    version: 1,
};

static DIGEST_ASSEMBLE: Decl = Decl {
    step: StepId::DigestAssemble,
    reads: &["PreparedPart", "SoundCues"],
    live: Live::Nothing,
    writes: Some("Script"),
    op: None,
    version: 1,
};

static RENDER_CAST: Decl = Decl {
    step: StepId::RenderCast,
    reads: &[],
    live: Live::Nothing,
    writes: Some("Cast"),
    op: None,
    version: 1,
};

static RENDER_LINES: Decl = Decl {
    step: StepId::RenderLines,
    reads: &["Script", "Cast"],
    live: Live::Nothing,
    writes: Some("TakeSpec"),
    op: None,
    version: 1,
};

static RENDER_SPEAK: Decl = Decl {
    step: StepId::RenderSpeak,
    reads: &["TakeSpec"],
    live: Live::Nothing,
    writes: Some("Take"),
    op: None,
    version: 1,
};

static RENDER_SOUND: Decl = Decl {
    step: StepId::RenderSound,
    reads: &["SoundCues"],
    live: Live::Nothing,
    writes: Some("SoundTake"),
    op: None,
    version: 1,
};

static MERGE_MIX: Decl = Decl {
    step: StepId::MergeMix,
    reads: &["Take"],
    live: Live::Nothing,
    writes: Some("ChapterAudio"),
    op: None,
    version: 1,
};

/// What the chain holds about a step.
pub fn decl(step: StepId) -> &'static Decl {
    match step {
        StepId::CrawlDiscover => &CRAWL_DISCOVER,
        StepId::CrawlFetch => &CRAWL_FETCH,
        StepId::CrawlExtract => &CRAWL_EXTRACT,
        StepId::CrawlClean => &CRAWL_CLEAN,
        StepId::DigestTranslate => &DIGEST_TRANSLATE,
        StepId::DigestRepair => &DIGEST_REPAIR,
        StepId::DigestJudge => &DIGEST_JUDGE,
        StepId::DigestPrepare => &DIGEST_PREPARE,
        StepId::DigestBible => &DIGEST_BIBLE,
        StepId::DigestAttribution => &DIGEST_ATTRIBUTION,
        StepId::DigestStaging => &DIGEST_STAGING,
        StepId::DigestSound => &DIGEST_SOUND,
        StepId::DigestAssemble => &DIGEST_ASSEMBLE,
        StepId::RenderCast => &RENDER_CAST,
        StepId::RenderLines => &RENDER_LINES,
        StepId::RenderSpeak => &RENDER_SPEAK,
        StepId::RenderSound => &RENDER_SOUND,
        StepId::MergeMix => &MERGE_MIX,
    }
}

#[cfg(test)]
mod tests;
