//! Ids that outlive names: chapters, events, lines, parts, takes, speakers.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

use crate::hex;
use crate::keys::sha256;

/// A chapter: the first 16 bytes of SHA-256 of its source URL, as 32 hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ChapterId([u8; 16]);

impl ChapterId {
    pub fn from_url(url: &str) -> Self {
        let mut id = [0u8; 16];
        id.copy_from_slice(&sha256(url.as_bytes()).as_bytes()[..16]);
        Self(id)
    }
}

impl fmt::Display for ChapterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(&self.0))
    }
}

impl FromStr for ChapterId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        hex::decode(s)
            .map(Self)
            .ok_or_else(|| format!("not a chapter id, which is 32 hex digits: {s}"))
    }
}

impl TryFrom<String> for ChapterId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<ChapterId> for String {
    fn from(id: ChapterId) -> String {
        id.to_string()
    }
}

/// One event of a prepared part, numbered from 1 within its chapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EventId {
    pub chapter: ChapterId,
    pub n: u32,
}

impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.chapter, self.n)
    }
}

impl FromStr for EventId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let (chapter, n) = s
            .rsplit_once(':')
            .ok_or_else(|| format!("not an event id: {s}"))?;
        Ok(Self {
            chapter: chapter.parse()?,
            n: n.parse().map_err(|_| format!("not an event id: {s}"))?,
        })
    }
}

impl TryFrom<String> for EventId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<EventId> for String {
    fn from(id: EventId) -> String {
        id.to_string()
    }
}

/// A part of a chapter: the slice one attribution call and one staging call read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PartId {
    pub chapter: ChapterId,
    pub index: u16,
}

impl fmt::Display for PartId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#p{}", self.chapter, self.index)
    }
}

impl FromStr for PartId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let (chapter, index) = s
            .rsplit_once("#p")
            .ok_or_else(|| format!("not a part id: {s}"))?;
        Ok(Self {
            chapter: chapter.parse()?,
            index: index.parse().map_err(|_| format!("not a part id: {s}"))?,
        })
    }
}

impl TryFrom<String> for PartId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<PartId> for String {
    fn from(id: PartId) -> String {
        id.to_string()
    }
}

/// A line is named by the id of its first source event.
pub type LineId = EventId;

/// One take: the speech of one line, the chapter's title, or one cue's sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum TakeId {
    Line { chapter: ChapterId, line: LineId },
    Title { chapter: ChapterId },
    Sound { chapter: ChapterId, cue: u32 },
}

impl TakeId {
    pub fn chapter(&self) -> ChapterId {
        match *self {
            TakeId::Line { chapter, .. }
            | TakeId::Title { chapter }
            | TakeId::Sound { chapter, .. } => chapter,
        }
    }
}

impl fmt::Display for TakeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            TakeId::Line { chapter, line } => {
                write!(f, "{chapter}:{n}", n = line.n)
            }
            TakeId::Title { chapter } => write!(f, "{chapter}#title"),
            TakeId::Sound { chapter, cue } => write!(f, "{chapter}#s{cue}"),
        }
    }
}

impl FromStr for TakeId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        if let Some(chapter) = s.strip_suffix("#title") {
            return Ok(Self::Title {
                chapter: chapter.parse()?,
            });
        }
        if let Some((chapter, cue)) = s.rsplit_once("#s") {
            let cue: u32 = cue.parse().map_err(|_| format!("not a take id: {s}"))?;
            if cue == 0 {
                return Err(format!("not a take id: {s}"));
            }
            return Ok(Self::Sound {
                chapter: chapter.parse()?,
                cue,
            });
        }
        let line: EventId = s.parse()?;
        Ok(Self::Line {
            chapter: line.chapter,
            line,
        })
    }
}

impl TryFrom<String> for TakeId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<TakeId> for String {
    fn from(id: TakeId) -> String {
        id.to_string()
    }
}

/// An entity of the bible: a character, a place or a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EntityId(pub u64);

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "E-{}", self.0)
    }
}

impl FromStr for EntityId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let n = s
            .strip_prefix("E-")
            .ok_or_else(|| format!("not an entity id: {s}"))?;
        n.parse()
            .map(Self)
            .map_err(|_| format!("not an entity id: {s}"))
    }
}

impl TryFrom<String> for EntityId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<EntityId> for String {
    fn from(id: EntityId) -> String {
        id.to_string()
    }
}

/// Who says a line. A script holds only the first three shapes; `Unnumbered`
/// appears in attribution and staging before `digest.assemble` numbers it,
/// and its `n` counts inside its own part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Speaker {
    Entity { id: EntityId },
    // Old artifacts carried a reserved `system` speaker.
    #[serde(alias = "system")]
    Narrator,
    Anonymous { chapter: ChapterId, n: u32 },
    Unnumbered { n: u32 },
}

/// What one job works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "unit", rename_all = "snake_case")]
pub enum Unit {
    Book,
    Chapter { id: ChapterId },
    Part { id: PartId },
    Take { id: TakeId },
}

impl Unit {
    /// The chapter a chapter, part or take unit belongs to.
    pub fn chapter(self) -> Option<ChapterId> {
        match self {
            Unit::Chapter { id } => Some(id),
            Unit::Part { id } => Some(id.chapter),
            Unit::Take { id } => Some(id.chapter()),
            Unit::Book => None,
        }
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unit::Book => f.write_str("book"),
            Unit::Chapter { id } => write!(f, "chapter {id}"),
            Unit::Part { id } => write!(f, "part {id}"),
            Unit::Take { id } => write!(f, "take {id}"),
        }
    }
}

#[cfg(test)]
mod tests;
