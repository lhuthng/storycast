//! The eighteen steps: their names, kinds, hooks, order and jumps (spec §4, §8).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// The four stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Crawl,
    Digest,
    Render,
    Merge,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Crawl => "crawl",
            Stage::Digest => "digest",
            Stage::Render => "render",
            Stage::Merge => "merge",
        }
    }
}

/// One node of work, named `stage.step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum StepId {
    CrawlDiscover,
    CrawlFetch,
    CrawlExtract,
    CrawlClean,
    DigestTranslate,
    DigestRepair,
    DigestJudge,
    DigestPrepare,
    DigestBible,
    DigestAttribution,
    DigestStaging,
    DigestSound,
    DigestAssemble,
    RenderCast,
    RenderLines,
    RenderSpeak,
    RenderSound,
    MergeMix,
}

impl StepId {
    pub const ALL: [StepId; 18] = [
        StepId::CrawlDiscover,
        StepId::CrawlFetch,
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
        StepId::RenderCast,
        StepId::RenderLines,
        StepId::RenderSpeak,
        StepId::RenderSound,
        StepId::MergeMix,
    ];

    pub fn name(self) -> &'static str {
        match self {
            StepId::CrawlDiscover => "crawl.discover",
            StepId::CrawlFetch => "crawl.fetch",
            StepId::CrawlExtract => "crawl.extract",
            StepId::CrawlClean => "crawl.clean",
            StepId::DigestTranslate => "digest.translate",
            StepId::DigestRepair => "digest.repair",
            StepId::DigestJudge => "digest.judge",
            StepId::DigestPrepare => "digest.prepare",
            StepId::DigestBible => "digest.bible",
            StepId::DigestAttribution => "digest.attribution",
            StepId::DigestStaging => "digest.staging",
            StepId::DigestSound => "digest.sound",
            StepId::DigestAssemble => "digest.assemble",
            StepId::RenderCast => "render.cast",
            StepId::RenderLines => "render.lines",
            StepId::RenderSpeak => "render.speak",
            StepId::RenderSound => "render.sound",
            StepId::MergeMix => "merge.mix",
        }
    }

    pub fn stage(self) -> Stage {
        match self {
            StepId::CrawlDiscover
            | StepId::CrawlFetch
            | StepId::CrawlExtract
            | StepId::CrawlClean => Stage::Crawl,
            StepId::DigestTranslate
            | StepId::DigestRepair
            | StepId::DigestJudge
            | StepId::DigestPrepare
            | StepId::DigestBible
            | StepId::DigestAttribution
            | StepId::DigestStaging
            | StepId::DigestSound
            | StepId::DigestAssemble => Stage::Digest,
            StepId::RenderCast
            | StepId::RenderLines
            | StepId::RenderSpeak
            | StepId::RenderSound => Stage::Render,
            StepId::MergeMix => Stage::Merge,
        }
    }
}

impl fmt::Display for StepId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for StepId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        StepId::ALL
            .into_iter()
            .find(|step| step.name() == s)
            .ok_or_else(|| format!("unknown step: {s}"))
    }
}

impl TryFrom<String> for StepId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<StepId> for String {
    fn from(step: StepId) -> String {
        step.name().to_owned()
    }
}

/// Where a function attaches inside a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hook {
    Pre,
    Prompt,
    Request,
    Effect,
    Post,
    Gate,
}

impl Hook {
    pub fn name(self) -> &'static str {
        match self {
            Hook::Pre => "pre",
            Hook::Prompt => "prompt",
            Hook::Request => "request",
            Hook::Effect => "effect",
            Hook::Post => "post",
            Hook::Gate => "gate",
        }
    }
}

impl fmt::Display for Hook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What a step's action is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Model,
    Driver,
    Op,
    Script,
}

/// How far a jump reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Part,
    Chapter,
}

/// One row of the jump table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Jump {
    pub from: StepId,
    pub to: StepId,
    pub scope: Scope,
    /// How many times one unit may take this jump.
    pub times: u32,
}

/// The kind of a step.
pub fn kind(step: StepId) -> Kind {
    match step {
        StepId::CrawlDiscover | StepId::CrawlFetch | StepId::CrawlExtract => Kind::Script,
        StepId::CrawlClean
        | StepId::DigestPrepare
        | StepId::DigestAssemble
        | StepId::RenderCast
        | StepId::RenderLines
        | StepId::RenderSound
        | StepId::MergeMix => Kind::Op,
        StepId::RenderSpeak => Kind::Driver,
        StepId::DigestTranslate
        | StepId::DigestRepair
        | StepId::DigestJudge
        | StepId::DigestBible
        | StepId::DigestAttribution
        | StepId::DigestStaging
        | StepId::DigestSound => Kind::Model,
    }
}

/// The hooks a step uses, in the order they run.
pub fn hooks(step: StepId) -> &'static [Hook] {
    if step == StepId::MergeMix {
        return &[Hook::Pre, Hook::Effect, Hook::Post, Hook::Gate];
    }
    match kind(step) {
        Kind::Model => &[
            Hook::Pre,
            Hook::Prompt,
            Hook::Request,
            Hook::Post,
            Hook::Gate,
        ],
        Kind::Driver => &[Hook::Pre, Hook::Request, Hook::Post, Hook::Gate],
        Kind::Op => &[Hook::Pre, Hook::Post, Hook::Gate],
        Kind::Script => &[Hook::Post, Hook::Gate],
    }
}

/// The `next` edge of a step; `None` where a chapter or a part ends. Readiness
/// makes the joins, so an edge is order and never a wait.
pub fn next(step: StepId) -> Option<StepId> {
    match step {
        StepId::CrawlDiscover | StepId::RenderCast | StepId::MergeMix => None,
        StepId::CrawlFetch => Some(StepId::CrawlExtract),
        StepId::CrawlExtract => Some(StepId::CrawlClean),
        StepId::CrawlClean => Some(StepId::DigestTranslate),
        StepId::DigestTranslate => Some(StepId::DigestRepair),
        StepId::DigestRepair => Some(StepId::DigestJudge),
        StepId::DigestJudge => Some(StepId::DigestPrepare),
        StepId::DigestPrepare => Some(StepId::DigestBible),
        StepId::DigestBible => Some(StepId::DigestAttribution),
        StepId::DigestAttribution => Some(StepId::DigestStaging),
        StepId::DigestStaging => Some(StepId::DigestSound),
        StepId::DigestSound => Some(StepId::DigestAssemble),
        StepId::DigestAssemble => Some(StepId::RenderLines),
        StepId::RenderLines => Some(StepId::RenderSpeak),
        StepId::RenderSpeak => Some(StepId::RenderSound),
        StepId::RenderSound => Some(StepId::MergeMix),
    }
}

/// The jumps a step's gate may ask for.
pub fn jumps(from: StepId) -> &'static [Jump] {
    const STAGING: [Jump; 2] = [
        Jump {
            from: StepId::DigestStaging,
            to: StepId::DigestAttribution,
            scope: Scope::Part,
            times: 1,
        },
        Jump {
            from: StepId::DigestStaging,
            to: StepId::DigestRepair,
            scope: Scope::Chapter,
            times: 1,
        },
    ];
    const ATTRIBUTION: [Jump; 2] = [
        Jump {
            from: StepId::DigestAttribution,
            to: StepId::DigestBible,
            scope: Scope::Chapter,
            times: 1,
        },
        Jump {
            from: StepId::DigestAttribution,
            to: StepId::DigestRepair,
            scope: Scope::Chapter,
            times: 1,
        },
    ];
    const JUDGE: [Jump; 1] = [Jump {
        from: StepId::DigestJudge,
        to: StepId::DigestRepair,
        scope: Scope::Chapter,
        times: 1,
    }];
    match from {
        StepId::DigestStaging => &STAGING,
        StepId::DigestAttribution => &ATTRIBUTION,
        StepId::DigestJudge => &JUDGE,
        _ => &[],
    }
}

#[cfg(test)]
mod tests;
