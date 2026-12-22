//! The library index: package facts, grouped by stage, step and point.

use super::*;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::steps::{hooks, Stage};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub kind: String,
    pub packages: BTreeMap<String, BTreeMap<String, IndexedPackage>>,
    pub stages: Vec<IndexedStage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedPackage {
    pub hash: Hash32,
    pub tags: Vec<String>,
    pub scripts: Vec<IndexedScript>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedScript {
    pub stem: String,
    pub file: String,
    pub point: String,
    pub parts: Vec<Hook>,
    pub summary: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedStage {
    pub stage: String,
    pub steps: Vec<IndexedStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedStep {
    pub step: String,
    pub points: Vec<IndexedPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedPoint {
    pub point: String,
    pub scripts: Vec<IndexedEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedEntry {
    pub package: String,
    pub version: String,
    pub stem: String,
    pub id: String,
    pub summary: String,
    pub tags: Vec<String>,
}

pub(crate) fn build(packages: &[Package]) -> Index {
    let mut by_package: BTreeMap<String, BTreeMap<String, IndexedPackage>> = BTreeMap::new();
    for package in packages {
        let scripts = package
            .scripts
            .iter()
            .map(|script| IndexedScript {
                stem: script.stem.clone(),
                file: script.file.clone(),
                point: script.point.clone(),
                parts: script.hooks.clone(),
                summary: script.summary.clone(),
                tags: script.tags.clone(),
            })
            .collect();
        by_package.entry(package.name.clone()).or_default().insert(
            package.version.clone(),
            IndexedPackage {
                hash: package.hash,
                tags: package.tags.clone(),
                scripts,
            },
        );
    }
    let mut stages = Vec::new();
    for stage in [Stage::Crawl, Stage::Digest, Stage::Render, Stage::Merge] {
        let mut steps = Vec::new();
        for step in StepId::ALL.into_iter().filter(|step| step.stage() == stage) {
            let mut points = Vec::new();
            for hook in hooks(step) {
                let mut entries: Vec<IndexedEntry> = Vec::new();
                let mut seen = BTreeSet::new();
                for package in packages {
                    for script in &package.scripts {
                        if script.step == step && script.hooks.contains(hook) {
                            let id = format!("{}/{}", package.name, script.stem);
                            if !seen.insert(id.clone()) {
                                continue;
                            }
                            entries.push(IndexedEntry {
                                package: package.name.clone(),
                                version: package.version.clone(),
                                stem: script.stem.clone(),
                                id,
                                summary: script.summary.clone(),
                                tags: script.tags.clone(),
                            });
                        }
                    }
                }
                if !entries.is_empty() {
                    points.push(IndexedPoint {
                        point: format!("{step}.{hook}"),
                        scripts: entries,
                    });
                }
            }
            if !points.is_empty() {
                steps.push(IndexedStep {
                    step: step.name().to_owned(),
                    points,
                });
            }
        }
        if !steps.is_empty() {
            stages.push(IndexedStage {
                stage: stage.name().to_owned(),
                steps,
            });
        }
    }
    Index {
        kind: "scripts".to_owned(),
        packages: by_package,
        stages,
    }
}
