//! Re-export of pure-Rust DSP primitives from `bm-score`.

pub(crate) use bm_score::dsp::{
    apply_atempo, apply_fades, apply_ffmpeg_voice_filter, apply_sox_chain, crossfade_loop,
    loudnorm_and_limit, mix_into, sidechain_compress,
};
