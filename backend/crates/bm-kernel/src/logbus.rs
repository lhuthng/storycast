//! Unified structured log bus: an in-memory ring, an NDJSON file with
//! rotation, live subscribers, and helpers for human output and failure tails.

use anyhow::{Context, Result};
use bm_protocol::{LogFilter, LogLevel, LogRecord};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::store::{BlobKind, BlobRef, Store};

const DEFAULT_RING_CAP: usize = 5_000;
const DEFAULT_MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const DEFAULT_MAX_FILES: usize = 5;

/// Shared structured log bus: ring buffer, optional NDJSON sink, subscribers.
#[derive(Clone)]
pub struct LogBus(Arc<Mutex<Inner>>);

struct Inner {
    ring: VecDeque<LogRecord>,
    ring_cap: usize,
    last_seq: u64,
    file: Option<FileSink>,
    subscribers: Vec<Sender<LogRecord>>,
}

struct FileSink {
    path: PathBuf,
    file: File,
    size: u64,
    max_file_bytes: u64,
    max_files: usize,
}

impl LogBus {
    /// A bus that keeps records only in memory.
    pub fn in_memory() -> Self {
        LogBus(Arc::new(Mutex::new(Inner {
            ring: VecDeque::new(),
            ring_cap: DEFAULT_RING_CAP,
            last_seq: 0,
            file: None,
            subscribers: Vec::new(),
        })))
    }

    /// A bus that appends NDJSON to `path` with default limits.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        Self::with_limits(
            path,
            DEFAULT_RING_CAP,
            DEFAULT_MAX_FILE_BYTES,
            DEFAULT_MAX_FILES,
        )
    }

    /// A bus with explicit ring capacity and file rotation limits.
    pub fn with_limits(
        path: impl Into<PathBuf>,
        ring_cap: usize,
        max_file_bytes: u64,
        max_files: usize,
    ) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let sink = FileSink {
            path,
            file,
            size,
            max_file_bytes: max_file_bytes.max(1),
            max_files: max_files.max(1),
        };
        let mut ring = VecDeque::with_capacity(ring_cap.min(512));
        let mut last_seq = 0u64;
        if let Ok(text) = std::fs::read_to_string(&sink.path) {
            for line in text.lines() {
                if let Ok(rec) = serde_json::from_str::<LogRecord>(line) {
                    last_seq = last_seq.max(rec.seq);
                    ring.push_back(rec);
                    while ring.len() > ring_cap {
                        ring.pop_front();
                    }
                }
            }
        }
        Ok(LogBus(Arc::new(Mutex::new(Inner {
            ring,
            ring_cap,
            last_seq,
            file: Some(sink),
            subscribers: Vec::new(),
        }))))
    }

    /// Assigns the next sequence number and timestamp, stores the record in the
    /// ring and file, and broadcasts it to live subscribers.
    pub fn emit(&self, mut record: LogRecord) -> LogRecord {
        let mut inner = self.lock();
        inner.last_seq += 1;
        record.seq = inner.last_seq;
        if record.ts.is_empty() {
            record.ts = now_iso8601();
        }
        inner.ring.push_back(record.clone());
        while inner.ring.len() > inner.ring_cap {
            inner.ring.pop_front();
        }
        if let Some(sink) = inner.file.as_mut() {
            sink.write(&record);
        }
        inner
            .subscribers
            .retain(|tx| tx.send(record.clone()).is_ok());
        record
    }

    /// Returns records from the ring matching `filter`, honoring `limit`.
    /// When `since_seq` is `None`, returns the most recent `limit` matches in
    /// chronological order; when `since_seq` is `Some(_)`, returns forward from it.
    pub fn query(&self, filter: &LogFilter) -> Vec<LogRecord> {
        let inner = self.lock();
        let limit = filter.limit.unwrap_or(usize::MAX);
        if filter.after_seq.is_some() {
            return inner
                .ring
                .iter()
                .filter(|record| filter.matches(record))
                .take(limit)
                .cloned()
                .collect();
        }
        let mut matched: Vec<LogRecord> = inner
            .ring
            .iter()
            .filter(|record| filter.matches(record))
            .cloned()
            .collect();
        if matched.len() > limit {
            let drop_n = matched.len() - limit;
            matched.drain(..drop_n);
        }
        matched
    }

    /// Registers a live subscriber for records emitted after this call.
    pub fn subscribe(&self) -> Receiver<LogRecord> {
        let (tx, rx) = mpsc::channel();
        self.lock().subscribers.push(tx);
        rx
    }

    /// The sequence number of the most recently emitted record, or zero.
    pub fn latest_seq(&self) -> u64 {
        self.lock().last_seq
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl FileSink {
    fn write(&mut self, record: &LogRecord) {
        let Ok(mut line) = serde_json::to_string(record) else {
            return;
        };
        line.push('\n');
        let len = line.len() as u64;
        if self.size > 0 && self.size + len > self.max_file_bytes {
            let _ = self.rotate();
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.size += len;
        }
    }

    fn rotate(&mut self) -> Result<()> {
        if self.max_files <= 1 {
            let _ = fs::remove_file(&self.path);
        } else {
            let _ = fs::remove_file(rotated_path(&self.path, self.max_files - 1));
            for index in (1..self.max_files - 1).rev() {
                let from = rotated_path(&self.path, index);
                if from.exists() {
                    let _ = fs::rename(&from, rotated_path(&self.path, index + 1));
                }
            }
            if self.path.exists() {
                let _ = fs::rename(&self.path, rotated_path(&self.path, 1));
            }
        }
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("opening {}", self.path.display()))?;
        self.size = 0;
        Ok(())
    }
}

fn rotated_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

/// One-line user-facing format: `[info @alias] Ch 22 · step: message`.
pub fn format_human(record: &LogRecord) -> String {
    let level = match record.level {
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Warn => "warn",
        LogLevel::Error => "error",
    };
    let mut line = format!("[{level}");
    if let Some(alias) = record.worker_alias.as_deref().filter(|a| !a.is_empty()) {
        line.push_str(&format!(" @{alias}"));
    }
    line.push(']');

    let mut context = Vec::new();
    if let Some(chapter) = &record.chapter {
        let label = match chapter.ordinal {
            Some(ordinal) => format!("Ch {ordinal}"),
            None => chapter.id.clone(),
        };
        if !label.is_empty() {
            context.push(label);
        }
    }
    if let Some(step) = record.step.as_deref().filter(|s| !s.is_empty()) {
        context.push(step.to_owned());
    }
    if !context.is_empty() {
        line.push(' ');
        line.push_str(&context.join(" · "));
        line.push(':');
    }
    line.push(' ');
    line.push_str(&record.message);
    line
}

/// Stores the last `max_bytes` of `tail` (on a UTF-8 boundary) as an artifact.
pub fn pin_failure_tail(store: &Store, tail: &str, max_bytes: usize) -> Result<BlobRef> {
    let bytes = tail.as_bytes();
    let slice = if bytes.len() <= max_bytes {
        bytes
    } else {
        let mut start = bytes.len() - max_bytes;
        while start < bytes.len() && !tail.is_char_boundary(start) {
            start += 1;
        }
        &bytes[start..]
    };
    store.put(BlobKind::Text, slice)
}

fn now_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_iso8601(secs)
}

fn format_iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

#[cfg(test)]
mod tests;
