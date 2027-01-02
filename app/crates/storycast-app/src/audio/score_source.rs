//! `rodio::Source` backed by `bm_score::ScoreStreamer` with lazy `POOL` blob
//! fetching, disk caching, and zero-click `try_seek`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::num::NonZeroU16;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::Duration;

use bm_score::{PlaybackControls, Score, ScoreStreamer};
use rodio::Source;

const BLOCK_SAMPLES: usize = 512;
const PREFETCH_AHEAD_MS: u32 = 20_000;
const PREROLL_MS: u32 = 500;

/// Streams a binary `.sco` Score directly into `rodio::Player`, lazily fetching
/// and decoding only the `POOL` audio blobs needed near the playhead.
pub(super) struct ScoreSource {
    score: Score,
    streamer: ScoreStreamer,
    controls: PlaybackControls,
    pcm: HashMap<u16, Vec<f32>>,
    failed: HashSet<u16>,
    sample_rate: u32,
    base_url: String,
    auth_token: String,
    cache_dir: PathBuf,
    http: reqwest::blocking::Client,
    buf: Vec<f32>,
    buf_pos: usize,
    buf_len: usize,
    last_prefetch_ms: Option<u32>,
}

impl ScoreSource {
    pub(super) fn new(
        score_bytes: &[u8],
        base_url: String,
        auth_token: String,
        cache_dir: PathBuf,
    ) -> Result<Self, String> {
        let score = Score::decode(score_bytes).map_err(|e| format!("decode .sco: {e}"))?;
        let sample_rate = score.meta.sample_rate.max(8_000);
        let controls = PlaybackControls::default();
        let streamer = ScoreStreamer::new(score.clone(), controls);
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        let mut src = Self {
            score,
            streamer,
            controls,
            pcm: HashMap::new(),
            failed: HashSet::new(),
            sample_rate,
            base_url,
            auth_token,
            cache_dir,
            http,
            buf: vec![0.0_f32; BLOCK_SAMPLES],
            buf_pos: 0,
            buf_len: 0,
            last_prefetch_ms: None,
        };
        src.ensure_window(0);
        Ok(src)
    }

    fn cursor_ms(&self) -> u32 {
        ((self.streamer.cursor_samples() as f64 / self.sample_rate as f64) * 1000.0)
            .round()
            .clamp(0.0, u32::MAX as f64) as u32
    }

    fn ensure_window(&mut self, center_ms: u32) {
        let start_ms = center_ms.saturating_sub(PREROLL_MS);
        let end_ms = center_ms.saturating_add(PREFETCH_AHEAD_MS);
        let needed = self
            .score
            .assets_in_window(start_ms, end_ms, &self.controls);
        for pool_idx in needed {
            if self.pcm.contains_key(&pool_idx) || self.failed.contains(&pool_idx) {
                continue;
            }
            if let Some(samples) = self.load_pool_asset(pool_idx) {
                self.pcm.insert(pool_idx, samples);
            } else {
                self.failed.insert(pool_idx);
            }
        }
        self.last_prefetch_ms = Some(center_ms);
    }

    fn load_pool_asset(&self, pool_idx: u16) -> Option<Vec<f32>> {
        let asset = self.score.pool.get(pool_idx as usize)?;
        let hash = asset.asset_ref.trim();
        if hash.is_empty() {
            return None;
        }
        let cached = self.cache_dir.join(format!("{hash}.audio"));
        if !cached.is_file() {
            let url = format!(
                "{}/media/blob/audio/{}",
                self.base_url.trim_end_matches('/'),
                hash
            );
            let resp = match self
                .http
                .get(&url)
                .bearer_auth(&self.auth_token)
                .send()
                .and_then(|r| r.error_for_status())
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[score_source] fetch pool[{pool_idx}] {hash} failed: {e}");
                    return None;
                }
            };
            let bytes = match resp.bytes() {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("[score_source] read pool[{pool_idx}] {hash} failed: {e}");
                    return None;
                }
            };
            if let Err(e) = std::fs::create_dir_all(&self.cache_dir)
                .and_then(|_| std::fs::write(&cached, &bytes))
            {
                eprintln!("[score_source] cache write pool[{pool_idx}] {hash} failed: {e}");
                return None;
            }
        }
        match decode_mono_f32(&cached, self.sample_rate) {
            Some(pcm) => Some(pcm),
            None => {
                eprintln!("[score_source] decode pool[{pool_idx}] {} failed", cached.display());
                None
            }
        }
    }
}

fn decode_mono_f32(path: &std::path::Path, target_sr: u32) -> Option<Vec<f32>> {
    let file = File::open(path).ok()?;
    let dec = rodio::Decoder::try_from(file).ok()?;
    let ch = usize::from(dec.channels().get()).max(1);
    let src_sr = dec.sample_rate().get();
    let interleaved: Vec<f32> = dec.collect();
    let mono: Vec<f32> = if ch == 1 {
        interleaved
    } else {
        interleaved
            .chunks(ch)
            .map(|frame| frame.iter().copied().sum::<f32>() / frame.len() as f32)
            .collect()
    };
    if src_sr == target_sr || mono.is_empty() {
        return Some(mono);
    }
    let ratio = src_sr as f64 / target_sr as f64;
    let out_len = ((mono.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = (pos as usize).min(mono.len() - 1);
        let next = (idx + 1).min(mono.len() - 1);
        let frac = (pos - idx as f64) as f32;
        out.push(mono[idx] * (1.0 - frac) + mono[next] * frac);
    }
    Some(out)
}

impl Iterator for ScoreSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.buf_pos >= self.buf_len {
            if self.streamer.is_finished() {
                return None;
            }
            let now_ms = self.cursor_ms();
            if self
                .last_prefetch_ms
                .is_none_or(|prev| now_ms.abs_diff(prev) >= 5_000)
            {
                self.ensure_window(now_ms);
            }
            self.buf_len = self.streamer.process_block(&mut self.buf, &self.pcm);
            self.buf_pos = 0;
            if self.buf_len == 0 {
                return None;
            }
        }
        let s = self.buf[self.buf_pos];
        self.buf_pos += 1;
        Some(s)
    }
}

impl Source for ScoreSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZeroU16 {
        NonZeroU16::new(1).unwrap()
    }

    fn sample_rate(&self) -> NonZeroU32 {
        NonZeroU32::new(self.sample_rate).unwrap()
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f64(
            self.streamer.total_samples() as f64 / self.sample_rate as f64,
        ))
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let target_ms = (pos.as_secs_f64() * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32;
        self.ensure_window(target_ms);
        self.streamer.seek(target_ms, &self.pcm);
        self.buf_pos = 0;
        self.buf_len = 0;
        Ok(())
    }
}
