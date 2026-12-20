//! The book: its chapter tree and the reading order that comes from it.

use serde::{Deserialize, Serialize};

use crate::contracts::{contract, Contract};
use crate::ids::ChapterId;

/// A volume, a section or a chapter of the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Volume,
    Section,
    Chapter,
}

/// A tree node's id: a numbered volume or section, or the chapter's own id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "snake_case")]
pub enum NodeId {
    Volume { n: u32 },
    Section { n: u32 },
    Chapter { id: ChapterId },
}

/// A chapter kind a node may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChapterKind {
    Prologue,
    Interlude,
    Extra,
}

/// One node of the tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    pub ordinal: u32,
    pub title: String,
    pub url: Option<String>,
    pub chapter: Option<ChapterKind>,
    pub children: Vec<Node>,
}

/// A book: its title, where it came from, and its chapter tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Book {
    pub title: String,
    pub source: String,
    pub tree: Vec<Node>,
}

impl Book {
    pub fn empty(title: &str) -> Book {
        Book {
            title: title.to_owned(),
            source: String::new(),
            tree: Vec::new(),
        }
    }

    /// Every chapter in reading order: the tree walked depth-first, children
    /// in the order they are listed.
    pub fn chapters(&self) -> Vec<ChapterId> {
        fn walk(nodes: &[Node], out: &mut Vec<ChapterId>) {
            for node in nodes {
                if let NodeId::Chapter { id } = node.id {
                    out.push(id);
                }
                walk(&node.children, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.tree, &mut out);
        out
    }

    pub fn find(&self, id: NodeId) -> Option<&Node> {
        fn walk(nodes: &[Node], id: NodeId) -> Option<&Node> {
            nodes.iter().find(|node| node.id == id).or_else(|| {
                nodes
                    .iter()
                    .filter_map(|node| walk(&node.children, id))
                    .next()
            })
        }
        walk(&self.tree, id)
    }
}

contract!(Book);

#[cfg(test)]
mod tests;
