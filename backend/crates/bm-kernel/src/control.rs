//! HTTP/JSON + SSE control plane servers for both the persistent per-workspace
//! Conductor and direct Worker inspection/control.

mod fleet_bridge;
mod conductor;
mod media;
mod worker;

pub use conductor::{ConductorHandle, ConductorServer};
pub use worker::{WorkerServer, WorkerServerHandle};

use axum::http::{header, HeaderMap};
use axum::response::sse::Event;
use bm_protocol::{ControlEvent, LogFilter, LogLevel};
use futures_core::Stream;
use serde::Deserialize;
use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::sync::mpsc;

/// Extracts a `Bearer <token>` header value.
pub(super) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    raw.strip_prefix("Bearer ").map(str::trim).filter(|t| !t.is_empty())
}

/// Query parameters for `GET /logs`.
#[derive(Debug, Default, Deserialize)]
pub(super) struct LogQuery {
    pub level: Option<LogLevel>,
    pub chapter: Option<String>,
    pub step: Option<String>,
    pub unit: Option<String>,
    pub worker: Option<String>,
    pub after_seq: Option<u64>,
    pub limit: Option<usize>,
}

impl LogQuery {
    pub(super) fn into_filter(self, forced_conductor: Option<String>) -> LogFilter {
        LogFilter {
            min_level: self.level,
            chapter_id: self.chapter,
            step: self.step,
            unit: self.unit,
            worker_id: self.worker,
            conductor_id: forced_conductor,
            after_seq: self.after_seq,
            limit: self.limit,
        }
    }
}

/// Thin `futures_core::Stream` adapter over an unbounded mpsc receiver for axum SSE.
pub(super) struct SseStream(pub(super) mpsc::UnboundedReceiver<Result<Event, Infallible>>);

impl Stream for SseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

pub(super) fn sse_event(ev: &ControlEvent) -> Option<Event> {
    let data = serde_json::to_string(ev).ok()?;
    Some(Event::default().data(data))
}

#[cfg(test)]
mod tests;
