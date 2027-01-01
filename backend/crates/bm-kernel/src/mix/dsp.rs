//! In-process audio DSP, voice FX, ducking, and loudness normalization.

mod atempo;
mod biquad;
mod dynamics;
mod ffmpeg;
mod sox;

pub(crate) use atempo::apply_atempo;
pub(crate) use dynamics::{
    apply_fades, crossfade_loop, loudnorm_and_limit, mix_into, sidechain_compress,
};
pub(crate) use ffmpeg::apply_ffmpeg_voice_filter;
pub(crate) use sox::apply_sox_chain;

fn db_to_linear(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

#[cfg(test)]
mod tests;
