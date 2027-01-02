//! Compact binary `.sco` Score format, timeline resolver, and pure-Rust DSP.

pub mod dsp;
mod format;
mod mixer;
mod resolve;

pub use format::{
    AccompCue, AnchorEdge, CastSpeaker, DuckParams, FadeDefaults, FxChain, FxEngine, LineText,
    PoolAsset, PoolKind, Score, ScoreAnchor, ScoreError, ScoreLine, ScoreMeta, TrackKind,
    FORMAT_VERSION, MAGIC,
};
pub use mixer::{
    encode_wav_s16_bytes, render_offline, sample_crossfade_loop, AssetPcmProvider, ScoreStreamer,
};
pub use resolve::{
    PlaybackControls, ResolvedCue, ResolvedSpeech, ResolvedSubtitle, ResolvedTimeline,
    TRACK_MASK_BED, TRACK_MASK_HIT, TRACK_MASK_MUSIC,
};

#[cfg(test)]
mod tests;
