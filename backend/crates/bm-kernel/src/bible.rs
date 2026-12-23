//! The bible: entities, names, dated state and progress, rebuilt from change sets (spec §10).

use serde::{Deserialize, Serialize};

use crate::contracts::{contract, Contract, EditBy};
use crate::ids::{ChapterId, EntityId, PartId};

mod fold;
mod mentions;
mod settle;
mod store;

pub(crate) use self::fold::active_name;
pub use self::mentions::mentions;
pub use self::settle::settle;
pub use self::store::{absorb, current, live_changes, rebuild};

/// What kind of thing an entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Character,
    Place,
    Thing,
}

/// What kind of name an entity has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameKind {
    Real,
    Alias,
    Title,
    Description,
}

/// One name of an entity, dated and sourced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Name {
    pub text: String,
    pub kind: NameKind,
    pub primary: bool,
    pub since: ChapterId,
    pub until: Option<ChapterId>,
    pub by: EditBy,
}

/// One thing true of an entity from a chapter on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub field: String,
    pub value: String,
    pub since: ChapterId,
    pub by: EditBy,
}

/// What a stage should do with an entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hint {
    pub field: String,
    pub values: Vec<String>,
    pub avoid: Vec<String>,
    pub confirmed: bool,
    pub since: ChapterId,
    pub by: EditBy,
}

/// A relation between two entities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub from: EntityId,
    pub kind: String,
    pub to: EntityId,
    pub since: ChapterId,
    pub until: Option<ChapterId>,
    pub by: EditBy,
}

/// One entity of the bible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entity {
    pub id: EntityId,
    pub kind: EntityKind,
    pub names: Vec<Name>,
    pub state: Vec<State>,
    pub hints: Vec<Hint>,
}

/// A word with a fixed reading or meaning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glossary {
    pub term: String,
    pub say_as: String,
    pub note: String,
    pub since: ChapterId,
    pub by: EditBy,
}

/// What one chapter did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub chapter: ChapterId,
    pub summary: String,
    pub present: Vec<EntityId>,
    pub place: Option<EntityId>,
}

/// The whole memory of a book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bible {
    pub version: u64,
    pub entities: Vec<Entity>,
    pub glossary: Vec<Glossary>,
    pub progress: Vec<Progress>,
    pub relations: Vec<Relation>,
}

/// A name a change adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameChange {
    pub text: String,
    pub kind: NameKind,
}

/// A state fact a change adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateChange {
    pub field: String,
    pub value: String,
}

/// A hint a change adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HintChange {
    pub field: String,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub avoid: Vec<String>,
}

/// One entity a change adds to or changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityChange {
    pub id: EntityId,
    pub kind: EntityKind,
    pub names: Vec<NameChange>,
    pub state: Vec<StateChange>,
    pub hints: Vec<HintChange>,
    pub by: EditBy,
}

/// One glossary entry a change adds or replaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryChange {
    pub term: String,
    pub say_as: String,
    pub note: String,
    pub by: EditBy,
}

/// What changed in one chapter's progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressChange {
    pub summary: String,
    pub present: Vec<EntityId>,
    pub place: Option<EntityId>,
}

/// The entities one part's text names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartMentions {
    pub part: PartId,
    pub entities: Vec<EntityId>,
}

/// One chapter's change set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibleChange {
    pub chapter: ChapterId,
    pub entities: Vec<EntityChange>,
    pub glossary: Vec<GlossaryChange>,
    pub progress: Option<ProgressChange>,
    pub mentions: Vec<PartMentions>,
}

contract!(Bible, BibleChange);

#[cfg(test)]
mod tests;
