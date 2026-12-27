//! The log of the boxes that worked for a conductor, beside its workspaces (spec §14).

use anyhow::Result;
use serde_json::{json, Map, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One line per event, at `<root>/boxes.jsonl`.
#[derive(Debug, Clone)]
pub struct Boxes {
    path: PathBuf,
}

impl Boxes {
    pub fn open(root: &Path) -> Boxes {
        Boxes {
            path: root.join("boxes.jsonl"),
        }
    }

    /// Writes one line: the time in seconds, the box, the event, and the
    /// fields of `what` when it is an object.
    pub fn note(&self, worker: &str, event: &str, what: Value) -> Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut line = Map::new();
        line.insert("time".to_owned(), json!(time));
        line.insert("box".to_owned(), json!(worker));
        line.insert("event".to_owned(), json!(event));
        if let Value::Object(fields) = what {
            for (field, value) in fields {
                if matches!(field.as_str(), "time" | "box" | "event") {
                    continue;
                }
                line.insert(field, value);
            }
        }
        let mut text = serde_json::to_string(&Value::Object(line))?;
        text.push('\n');
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(text.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
