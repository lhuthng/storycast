//! WASM bindings for `bm-score`: live `AudioWorklet` streaming, WebVTT/SRT
//! captions, and client-side WAV bounce.

use std::collections::HashMap;

use bm_score::{
    encode_wav_s16_bytes, render_offline, PlaybackControls, Score, ScoreStreamer,
};
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[derive(Serialize)]
struct PoolInfo<'a> {
    index: u16,
    asset_ref: &'a str,
    duration_ms: u32,
    sample_rate: u32,
    channels: u8,
}

#[wasm_bindgen]
pub struct WasmScore {
    score: Score,
    pcm: HashMap<u16, Vec<f32>>,
}

#[wasm_bindgen]
impl WasmScore {
    #[wasm_bindgen(constructor)]
    pub fn from_bytes(bytes: &[u8]) -> Result<WasmScore, JsValue> {
        let score = Score::decode(bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(WasmScore {
            score,
            pcm: HashMap::new(),
        })
    }

    pub fn summary(&self) -> String {
        self.score.summary()
    }

    pub fn sample_rate(&self) -> u32 {
        self.score.meta.sample_rate
    }

    pub fn assets_in_window(
        &self,
        start_ms: u32,
        end_ms: u32,
        pause_scale: f32,
        sfx_enabled: bool,
    ) -> Vec<u16> {
        self.score.assets_in_window(
            start_ms,
            end_ms,
            &PlaybackControls {
                pause_scale,
                sfx_enabled,
                ..PlaybackControls::default()
            },
        )
    }

    pub fn pool_json(&self) -> Result<String, JsValue> {
        let list: Vec<PoolInfo<'_>> = self
            .score
            .pool
            .iter()
            .enumerate()
            .map(|(i, a)| PoolInfo {
                index: i as u16,
                asset_ref: &a.asset_ref,
                duration_ms: a.duration_ms,
                sample_rate: a.sample_rate,
                channels: a.channels,
            })
            .collect();
        serde_json::to_string(&list).map_err(|e| JsValue::from_str(&e.to_string()))
    }

    pub fn webvtt(&self, pause_scale: f32) -> String {
        let tl = self.score.resolve(&PlaybackControls {
            pause_scale,
            ..PlaybackControls::default()
        });
        tl.to_webvtt()
    }

    pub fn srt(&self, pause_scale: f32) -> String {
        let tl = self.score.resolve(&PlaybackControls {
            pause_scale,
            ..PlaybackControls::default()
        });
        tl.to_srt()
    }

    pub fn register_pcm(&mut self, pool_index: u16, pcm: &[f32]) {
        self.pcm.insert(pool_index, pcm.to_vec());
    }

    pub fn unregister_pcm(&mut self, pool_index: u16) {
        self.pcm.remove(&pool_index);
    }

    pub fn bounce_wav(
        &self,
        pause_scale: f32,
        sfx_enabled: bool,
        ambience_gain_db: f32,
        music_gain_db: f32,
    ) -> Result<Vec<u8>, JsValue> {
        let controls = PlaybackControls {
            pause_scale,
            sfx_enabled,
            ambience_gain_db,
            music_gain_db,
            muted_tracks: 0,
        };
        let samples = render_offline(&self.score, &controls, &self.pcm)
            .map_err(|e| JsValue::from_str(&e))?;
        Ok(encode_wav_s16_bytes(&samples, self.score.meta.sample_rate))
    }
}

#[wasm_bindgen]
pub struct WasmStreamer {
    streamer: ScoreStreamer,
    pcm: HashMap<u16, Vec<f32>>,
}

#[wasm_bindgen]
impl WasmStreamer {
    #[wasm_bindgen(constructor)]
    pub fn new(score_bytes: &[u8]) -> Result<WasmStreamer, JsValue> {
        let score = Score::decode(score_bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(WasmStreamer {
            streamer: ScoreStreamer::new(score, PlaybackControls::default()),
            pcm: HashMap::new(),
        })
    }

    pub fn register_pcm(&mut self, pool_index: u16, pcm: &[f32]) {
        self.pcm.insert(pool_index, pcm.to_vec());
    }

    pub fn unregister_pcm(&mut self, pool_index: u16) {
        self.pcm.remove(&pool_index);
    }

    pub fn set_controls(
        &mut self,
        pause_scale: f32,
        sfx_enabled: bool,
        ambience_gain_db: f32,
        music_gain_db: f32,
        muted_tracks: u8,
    ) {
        self.streamer.set_controls(PlaybackControls {
            pause_scale,
            sfx_enabled,
            ambience_gain_db,
            music_gain_db,
            muted_tracks,
        });
    }

    pub fn seek_ms(&mut self, target_ms: u32) {
        self.streamer.seek(target_ms, &self.pcm);
    }

    pub fn total_samples(&self) -> usize {
        self.streamer.total_samples()
    }

    pub fn cursor_samples(&self) -> usize {
        self.streamer.cursor_samples()
    }

    pub fn is_finished(&self) -> bool {
        self.streamer.is_finished()
    }

    pub fn process_block(&mut self, out: &mut [f32]) -> usize {
        self.streamer.process_block(out, &self.pcm)
    }
}
