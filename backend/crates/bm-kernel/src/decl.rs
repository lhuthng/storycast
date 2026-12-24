//! The eighteen steps as data: what each reads, what it writes and which
//! kernel op runs it (spec §4).

use crate::steps::StepId;

/// What a step reads that no step wrote (spec §4): the `crawl` section of
/// the settings, and the chapter's node in the Book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    Nothing,
    Crawl,
    CrawlAndChapter,
}

/// Origin bundle families a step reads when dispatched to a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginNeed {
    Engine,
    Voices,
    SoundVocab,
    SoundClips,
    SoundFx,
    Adapter,
}

/// One node of the chain.
pub struct Decl {
    pub step: StepId,
    /// The contracts the step reads.
    pub reads: &'static [&'static str],
    /// The contracts the step reads, when the first one there is the one.
    pub one_of: &'static [&'static str],
    /// What it reads that no step wrote.
    pub live: Live,
    /// What the step writes; `None` where its contract is not built yet.
    pub writes: Option<&'static str>,
    /// Whether the step works part by part on its input's text.
    pub parts: bool,
    /// Whether a chapter step reads its contracts across every current part.
    pub all_parts: bool,
    /// Whether each part is stored under its own part unit.
    pub writes_parts: bool,
    /// Whether each part is its own model job on a part unit.
    pub part_job: bool,
    /// Whether each take is its own driver job on a take unit.
    pub take_job: bool,
    /// Origin bundles this step reads (used for lazy worker shipping).
    pub origins: &'static [OriginNeed],
    /// Bumped when the step's own action changes, so that its artifacts re-key.
    pub version: u32,
}

static CRAWL_DISCOVER: Decl = Decl {
    step: StepId::CrawlDiscover,
    reads: &[],
    one_of: &[],
    live: Live::Crawl,
    writes: Some("Book"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[],
    version: 1,
};

static CRAWL_FETCH: Decl = Decl {
    step: StepId::CrawlFetch,
    reads: &[],
    one_of: &[],
    live: Live::CrawlAndChapter,
    writes: Some("RawPage"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[],
    version: 1,
};

static CRAWL_EXTRACT: Decl = Decl {
    step: StepId::CrawlExtract,
    reads: &["RawPage"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("CrawlResult"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[],
    version: 1,
};

static CRAWL_CLEAN: Decl = Decl {
    step: StepId::CrawlClean,
    reads: &["CrawlResult"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("SourceText"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[],
    version: 1,
};

static DIGEST_TRANSLATE: Decl = Decl {
    step: StepId::DigestTranslate,
    reads: &["SourceText"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("TranslatedText"),
    parts: true,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 1,
};

static DIGEST_REPAIR: Decl = Decl {
    step: StepId::DigestRepair,
    // The translation when there is one, else the source text.
    reads: &[],
    one_of: &["TranslatedText", "SourceText"],
    live: Live::Nothing,
    writes: Some("ChapterText"),
    parts: true,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 1,
};

static DIGEST_JUDGE: Decl = Decl {
    step: StepId::DigestJudge,
    reads: &["ChapterText"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("Judgment"),
    parts: true,
    all_parts: false,
    writes_parts: true,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 1,
};

static DIGEST_PREPARE: Decl = Decl {
    step: StepId::DigestPrepare,
    reads: &["ChapterText"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("PreparedPart"),
    parts: true,
    all_parts: false,
    writes_parts: true,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 1,
};

static DIGEST_BIBLE: Decl = Decl {
    step: StepId::DigestBible,
    reads: &["PreparedPart"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("BibleChange"),
    parts: false,
    all_parts: true,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 1,
};

static DIGEST_ATTRIBUTION: Decl = Decl {
    step: StepId::DigestAttribution,
    reads: &["PreparedPart"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("Attribution"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: true,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 1,
};

static DIGEST_STAGING: Decl = Decl {
    step: StepId::DigestStaging,
    reads: &["PreparedPart", "Attribution"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("StagedPart"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: true,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 1,
};

static DIGEST_SOUND: Decl = Decl {
    step: StepId::DigestSound,
    reads: &["StagedPart"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("SoundCues"),
    parts: false,
    all_parts: true,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Adapter, OriginNeed::SoundVocab],
    version: 1,
};

static DIGEST_ASSEMBLE: Decl = Decl {
    step: StepId::DigestAssemble,
    reads: &["PreparedPart", "StagedPart", "SoundCues"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("Script"),
    parts: false,
    all_parts: true,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Adapter],
    version: 2,
};

static RENDER_CAST: Decl = Decl {
    step: StepId::RenderCast,
    reads: &["Bible"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("Cast"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Engine, OriginNeed::Voices],
    version: 1,
};

static RENDER_LINES: Decl = Decl {
    step: StepId::RenderLines,
    reads: &["Script", "Cast"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("TakeSpec"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::Engine, OriginNeed::Voices],
    version: 1,
};

static RENDER_SPEAK: Decl = Decl {
    step: StepId::RenderSpeak,
    reads: &["TakeSpec"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("Take"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: true,
    origins: &[OriginNeed::Engine, OriginNeed::Voices],
    version: 1,
};

static RENDER_SOUND: Decl = Decl {
    step: StepId::RenderSound,
    reads: &["SoundCues"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("SoundTake"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::SoundClips],
    version: 2,
};

static MERGE_MIX: Decl = Decl {
    step: StepId::MergeMix,
    reads: &["Script", "Take", "SoundTake"],
    one_of: &[],
    live: Live::Nothing,
    writes: Some("ChapterAudio"),
    parts: false,
    all_parts: false,
    writes_parts: false,
    part_job: false,
    take_job: false,
    origins: &[OriginNeed::SoundFx],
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
