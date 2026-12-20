//! The book: its chapter tree and the reading order that comes from it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    #[serde(default)]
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

    /// The tree as a re-crawl leaves it (spec §10): the chapters the book
    /// has keep their place, and each takes what the site says of it now; a
    /// chapter the site no longer lists stays; the new ones join the end, in
    /// the site's order. Your structure stands.
    pub fn reconcile(previous: Option<&Book>, found: Book) -> Book {
        let Some(previous) = previous else {
            return found;
        };
        let mut theirs = BTreeMap::new();
        let mut listed = Vec::new();
        gather(&found.tree, &mut theirs, &mut listed);
        let mut tree = previous.tree.clone();
        for node in &mut tree {
            renew(node, &theirs);
        }
        let had = previous.chapters();
        for node in listed {
            if let NodeId::Chapter { id } = node.id {
                if !had.contains(&id) {
                    tree.push(node);
                }
            }
        }
        Book {
            title: found.title,
            source: found.source,
            tree,
        }
    }
}

/// The site's word on every chapter it lists, and its chapter nodes in reading order.
fn gather<'a>(
    nodes: &'a [Node],
    theirs: &mut BTreeMap<ChapterId, &'a Node>,
    listed: &mut Vec<Node>,
) {
    for node in nodes {
        if let NodeId::Chapter { id } = node.id {
            theirs.insert(id, node);
            listed.push(node.clone());
        }
        gather(&node.children, theirs, listed);
    }
}

/// A chapter node takes what the site says of it now; its children are walked the same.
fn renew(node: &mut Node, theirs: &BTreeMap<ChapterId, &Node>) {
    if let NodeId::Chapter { id } = node.id {
        if let Some(new) = theirs.get(&id) {
            node.ordinal = new.ordinal;
            node.title = new.title.clone();
            node.url = new.url.clone();
            node.chapter = new.chapter;
        }
    }
    for child in &mut node.children {
        renew(child, theirs);
    }
}

contract!(Book);

#[cfg(test)]
mod tests;
