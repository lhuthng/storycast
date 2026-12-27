//! Observable log records and filter predicates shared by conductor, worker,
//! and system emitters.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Severity of a log record, ordered Debug < Info < Warn < Error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// Component that produced a log record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogSource {
    Conductor,
    Worker,
    System,
}

/// Chapter context attached to a log record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordinal: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// One log line emitted along the pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogRecord {
    pub seq: u64,
    pub ts: String,
    pub level: LogLevel,
    pub source: LogSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conductor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter: Option<ChapterRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub meta: Value,
}

/// Query predicate over a log stream; `limit` is applied by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LogFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_level: Option<LogLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conductor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl LogFilter {
    /// Whether `record` satisfies every populated field of this filter.
    pub fn matches(&self, record: &LogRecord) -> bool {
        let level_ok = self
            .min_level
            .is_none_or(|min| record.level >= min);
        let chapter_ok = self
            .chapter_id
            .as_ref()
            .is_none_or(|id| record.chapter.as_ref().is_some_and(|c| c.id == *id));
        let step_ok = self
            .step
            .as_ref()
            .is_none_or(|step| record.step.as_ref() == Some(step));
        let unit_ok = self
            .unit
            .as_ref()
            .is_none_or(|unit| record.unit.as_ref() == Some(unit));
        let worker_ok = self
            .worker_id
            .as_ref()
            .is_none_or(|id| record.worker_id.as_ref() == Some(id));
        let conductor_ok = self
            .conductor_id
            .as_ref()
            .is_none_or(|id| record.conductor_id.as_ref() == Some(id));
        let seq_ok = self.after_seq.is_none_or(|after| record.seq > after);
        level_ok
            && chapter_ok
            && step_ok
            && unit_ok
            && worker_ok
            && conductor_ok
            && seq_ok
    }
}

#[cfg(test)]
mod tests;
