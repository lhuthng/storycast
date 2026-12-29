//! HTTP Range (`206 Partial Content` / `200 OK`) blob streaming for audio playback.

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use crate::keys::Hash32;
use crate::store::{BlobKind, Store};

/// Serves a content-addressed blob from `store` with optional `Range: bytes=start-end`.
pub(super) fn serve_blob_range(
    store: &Store,
    kind_str: &str,
    hash_str: &str,
    headers: &HeaderMap,
) -> Response {
    let kind = match kind_str {
        "audio" => BlobKind::Audio,
        "text" => BlobKind::Text,
        "model" => BlobKind::Model,
        "bundle" => BlobKind::Bundle,
        _ => return (StatusCode::BAD_REQUEST, "unknown blob kind").into_response(),
    };
    let Ok(hash) = hash_str.parse::<Hash32>() else {
        return (StatusCode::BAD_REQUEST, "invalid blob hash").into_response();
    };
    let path = store.path(kind, &hash);
    let Ok(mut file) = File::open(&path) else {
        return (StatusCode::NOT_FOUND, "blob not found").into_response();
    };
    let Ok(meta) = file.metadata() else {
        return (StatusCode::NOT_FOUND, "blob not found").into_response();
    };
    let total = meta.len();
    let mut head = [0u8; 12];
    let head_len = read_head(&mut file, &mut head);
    let content_type = sniff_content_type(kind, &head[..head_len]);

    if let Some(raw_range) = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
    {
        match parse_single_range(raw_range, total) {
            Some((start, end)) => {
                let want = end - start + 1;
                if file.seek(SeekFrom::Start(start)).is_err() {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                let mut slice = Vec::with_capacity(want as usize);
                if file.by_ref().take(want).read_to_end(&mut slice).is_err() {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                let len = slice.len();
                return Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, content_type)
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {start}-{end}/{total}"),
                    )
                    .header(header::CONTENT_LENGTH, len.to_string())
                    .body(Body::from(slice))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            }
            None => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                    .body(Body::empty())
                    .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response());
            }
        }
    }

    if file.seek(SeekFrom::Start(0)).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let mut bytes = Vec::with_capacity(total as usize);
    if file.read_to_end(&mut bytes).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn read_head(file: &mut File, buf: &mut [u8]) -> usize {
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    total
}

fn parse_single_range(raw: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = raw.strip_prefix("bytes=")?.trim();
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        let parsed: u64 = end_s.parse().ok()?;
        parsed.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

fn sniff_content_type(kind: BlobKind, bytes: &[u8]) -> &'static str {
    if kind == BlobKind::Text {
        return "text/plain; charset=utf-8";
    }
    if bytes.starts_with(b"RIFF") && bytes.len() >= 12 && &bytes[8..12] == b"WAVE" {
        return "audio/wav";
    }
    if bytes.starts_with(b"ID3") || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0) {
        return "audio/mpeg";
    }
    if bytes.starts_with(b"OggS") {
        return "audio/ogg";
    }
    if bytes.starts_with(b"fLaC") {
        return "audio/flac";
    }
    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        return "audio/mp4";
    }
    "application/octet-stream"
}
