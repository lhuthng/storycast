//! In-process audio decoding, resampling, and encoding.

use std::borrow::Cow;
use std::fs::File;
use std::io::{Cursor, ErrorKind};
use std::path::Path;

use bm_protocol::{
    MixOutputConfig, MixOutputFormat, MixOutputQuality, SegmentAudioConfig, SegmentAudioFormat,
};
use flacenc::bitsink::ByteSink;
use flacenc::component::BitRepr;
use flacenc::error::Verify;
use mp3lame_encoder::{Bitrate, Builder as Mp3Builder, DualPcm, FlushNoGap, MonoPcm, Quality};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Mono `f32` audio buffer normalized to `[-1.0, 1.0]`.
#[derive(Debug, Clone)]
pub(crate) struct AudioBuf {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// Decodes an audio file (WAV, MP3, OGG/Vorbis, FLAC, AAC/M4A) into mono `f32`.
pub(crate) fn decode_file(path: &Path) -> Result<AudioBuf, String> {
    let file = File::open(path)
        .map_err(|e| format!("failed to open audio file {}: {e}", path.display()))?;
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    decode_stream(mss, hint)
}

/// Decodes audio bytes into mono `f32`, using an optional extension hint.
pub(crate) fn decode_bytes(bytes: &[u8], hint_ext: Option<&str>) -> Result<AudioBuf, String> {
    let mut hint = Hint::new();
    if let Some(ext) = hint_ext {
        hint.with_extension(ext);
    }
    let cursor = Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());
    decode_stream(mss, hint)
}

fn decode_stream(mss: MediaSourceStream, hint: Hint) -> Result<AudioBuf, String> {
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("failed to probe audio stream: {e}"))?;

    let mut format = probed.format;
    let track = format
        .default_track()
        .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .or_else(|| {
            format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        })
        .ok_or_else(|| "no supported audio track found".to_owned())?;

    let track_id = track.id;
    let mut sample_rate = track.codec_params.sample_rate;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("failed to create audio decoder: {e}"))?;

    let mut samples = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(format!("failed to read audio packet: {err}")),
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(format!("failed to decode audio packet: {err}")),
        };

        let spec = *decoded.spec();
        if sample_rate.is_none() {
            sample_rate = Some(spec.rate);
        }

        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
        if buf.capacity() < decoded.capacity() {
            *buf = SampleBuffer::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);

        let channels = spec.channels.count().max(1);
        let interleaved = buf.samples();
        if channels == 1 {
            samples.extend_from_slice(interleaved);
        } else {
            let inv = 1.0 / channels as f32;
            samples.reserve(interleaved.len() / channels);
            for frame in interleaved.chunks_exact(channels) {
                let sum: f32 = frame.iter().copied().sum();
                samples.push(sum * inv);
            }
        }
    }

    if samples.is_empty() {
        return Err("decoded audio contains 0 samples".to_owned());
    }
    let sample_rate = sample_rate
        .filter(|&r| r > 0)
        .ok_or_else(|| "audio track missing valid sample rate".to_owned())?;

    Ok(AudioBuf {
        samples,
        sample_rate,
    })
}

/// Resamples mono `f32` audio from `from_rate` to `to_rate`, preserving expected length.
pub(crate) fn resample_mono(
    samples: &[f32],
    from_rate: u32,
    to_rate: u32,
) -> Result<Vec<f32>, String> {
    if from_rate == 0 || to_rate == 0 {
        return Err(format!(
            "invalid sample rates for resampling: {from_rate} -> {to_rate}"
        ));
    }
    if from_rate == to_rate || samples.is_empty() {
        return Ok(samples.to_vec());
    }

    let ratio = f64::from(to_rate) / f64::from(from_rate);
    let expected_len = ((samples.len() as f64) * ratio).round() as usize;
    let chunk_size = 1024;
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };

    let mut resampler = SincFixedIn::<f32>::new(ratio, 1.0, params, chunk_size, 1)
        .map_err(|e| format!("failed to initialize resampler: {e}"))?;

    let delay = resampler.output_delay();
    let target_raw = delay + expected_len;
    let mut raw = Vec::with_capacity(target_raw + resampler.output_frames_max());

    let mut pos = 0;
    while pos + chunk_size <= samples.len() {
        let out = resampler
            .process(&[&samples[pos..pos + chunk_size]], None)
            .map_err(|e| format!("resampling failed: {e}"))?;
        raw.extend_from_slice(&out[0]);
        pos += chunk_size;
    }

    if pos < samples.len() {
        let out = resampler
            .process_partial(Some(&[&samples[pos..]]), None)
            .map_err(|e| format!("resampling tail failed: {e}"))?;
        raw.extend_from_slice(&out[0]);
    }

    // Flush internal sinc filter delay so short clips retain their full length.
    while raw.len() < target_raw {
        let out = resampler
            .process_partial::<&[f32]>(None, None)
            .map_err(|e| format!("resampling flush failed: {e}"))?;
        if out[0].is_empty() {
            break;
        }
        raw.extend_from_slice(&out[0]);
    }

    let mut result = if raw.len() > delay {
        raw[delay..].to_vec()
    } else {
        Vec::new()
    };
    result.resize(expected_len, 0.0);
    Ok(result)
}

/// Writes mono `f32` samples as 16-bit PCM WAV (duplicating to L/R when `channels == 2`).
pub(crate) fn write_wav_s16(
    path: &Path,
    samples: &[f32],
    sample_rate: u32,
    channels: u8,
) -> Result<(), String> {
    if !matches!(channels, 1 | 2) {
        return Err(format!("unsupported WAV channel count: {channels}"));
    }
    if sample_rate == 0 {
        return Err("invalid WAV sample rate: 0".to_owned());
    }

    let spec = hound::WavSpec {
        channels: u16::from(channels),
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)
        .map_err(|e| format!("failed to create WAV {}: {e}", path.display()))?;

    for &s in samples {
        let v = f32_to_i16(s);
        writer
            .write_sample(v)
            .map_err(|e| format!("failed to write WAV sample: {e}"))?;
        if channels == 2 {
            writer
                .write_sample(v)
                .map_err(|e| format!("failed to write WAV sample: {e}"))?;
        }
    }

    writer
        .finalize()
        .map_err(|e| format!("failed to finalize WAV {}: {e}", path.display()))
}

/// Encodes mono `f32` samples to the configured output format, resampling if needed.
pub(crate) fn encode_output(
    path: &Path,
    samples: &[f32],
    src_rate: u32,
    cfg: &MixOutputConfig,
) -> Result<(), String> {
    if matches!(cfg.format, MixOutputFormat::M4a | MixOutputFormat::Ogg) {
        return Err("format_needs_ffmpeg".to_owned());
    }
    if !matches!(cfg.channels, 1 | 2) {
        return Err(format!("unsupported output channel count: {}", cfg.channels));
    }
    if cfg.sample_rate == 0 {
        return Err("invalid output sample rate: 0".to_owned());
    }

    let audio: Cow<'_, [f32]> = if src_rate == cfg.sample_rate {
        Cow::Borrowed(samples)
    } else {
        Cow::Owned(resample_mono(samples, src_rate, cfg.sample_rate)?)
    };

    match cfg.format {
        MixOutputFormat::Wav => write_wav_s16(path, &audio, cfg.sample_rate, cfg.channels),
        MixOutputFormat::Flac => {
            encode_flac(path, &audio, cfg.sample_rate, cfg.channels, cfg.quality)
        }
        MixOutputFormat::Mp3 => encode_mp3(
            path,
            &audio,
            cfg.sample_rate,
            cfg.channels,
            &cfg.bitrate,
            cfg.quality,
        ),
        MixOutputFormat::M4a | MixOutputFormat::Ogg => unreachable!(),
    }
}

/// Transcodes a rendered speech segment according to `speak.audio` settings.
pub(crate) fn encode_segment_bytes(
    raw: &[u8],
    hint_ext: Option<&str>,
    cfg: &SegmentAudioConfig,
) -> Result<Vec<u8>, String> {
    if !cfg.needs_transcode() {
        return Ok(raw.to_vec());
    }
    let decoded = decode_bytes(raw, hint_ext)?;
    let target_rate = cfg.sample_rate.unwrap_or(decoded.sample_rate);
    let samples = if target_rate == decoded.sample_rate {
        decoded.samples
    } else {
        resample_mono(&decoded.samples, decoded.sample_rate, target_rate)?
    };
    let dir = tempfile::tempdir().map_err(|e| format!("segment temp dir: {e}"))?;
    let out = dir.path().join(format!("seg.{}", cfg.format.ext()));
    match cfg.format {
        SegmentAudioFormat::Wav => write_wav_s16(&out, &samples, target_rate, 1)?,
        SegmentAudioFormat::Flac => encode_flac(&out, &samples, target_rate, 1, cfg.quality)?,
        SegmentAudioFormat::Mp3 => {
            encode_mp3(&out, &samples, target_rate, 1, &cfg.bitrate, cfg.quality)?
        }
    }
    std::fs::read(&out).map_err(|e| format!("reading encoded segment: {e}"))
}

/// Decodes an audio file and returns its duration in seconds.
pub(crate) fn probe_duration(path: &Path) -> Result<f64, String> {
    let buf = decode_file(path)?;
    Ok(buf.samples.len() as f64 / f64::from(buf.sample_rate))
}

fn f32_to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

fn encode_flac(
    path: &Path,
    samples: &[f32],
    sample_rate: u32,
    channels: u8,
    quality: MixOutputQuality,
) -> Result<(), String> {
    let ch = usize::from(channels);
    let mut pcm = Vec::with_capacity(samples.len() * ch);
    for &s in samples {
        let v = i32::from(f32_to_i16(s));
        pcm.push(v);
        if channels == 2 {
            pcm.push(v);
        }
    }

    let mut raw_cfg = flacenc::config::Encoder::default();
    raw_cfg.block_size = match quality {
        MixOutputQuality::Fast => 1152,
        MixOutputQuality::Balanced => 4096,
        MixOutputQuality::Best => 4608,
    };
    let config = raw_cfg
        .into_verified()
        .map_err(|(_, e)| format!("invalid FLAC encoder config: {e}"))?;
    let source = flacenc::source::MemSource::from_samples(&pcm, ch, 16, sample_rate as usize);
    let mut stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| format!("FLAC encoding failed: {e}"))?;
    // Fixed-blocksize FLAC requires min == max block size in STREAMINFO even when
    // the final frame is shorter; flacenc shrinks min_block_size on the tail frame.
    stream
        .stream_info_mut()
        .set_block_sizes(config.block_size, config.block_size)
        .map_err(|e| format!("failed to set FLAC block sizes: {e}"))?;

    let mut sink = ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| format!("failed to serialize FLAC stream: {e}"))?;
    std::fs::write(path, sink.as_slice())
        .map_err(|e| format!("failed to write FLAC {}: {e}", path.display()))
}

fn encode_mp3(
    path: &Path,
    samples: &[f32],
    sample_rate: u32,
    channels: u8,
    bitrate_str: &str,
    quality: MixOutputQuality,
) -> Result<(), String> {
    let brate = parse_mp3_bitrate(bitrate_str)?;
    let lame_quality = match quality {
        MixOutputQuality::Fast => Quality::Decent,
        MixOutputQuality::Balanced => Quality::Good,
        MixOutputQuality::Best => Quality::Best,
    };
    let mut encoder = Mp3Builder::new()
        .ok_or_else(|| "failed to allocate MP3 encoder".to_owned())?
        .with_num_channels(channels)
        .map_err(|e| format!("failed to set MP3 channels: {e}"))?
        .with_sample_rate(sample_rate)
        .map_err(|e| format!("failed to set MP3 sample rate: {e}"))?
        .with_brate(brate)
        .map_err(|e| format!("failed to set MP3 bitrate: {e}"))?
        .with_quality(lame_quality)
        .map_err(|e| format!("failed to set MP3 quality: {e}"))?
        .build()
        .map_err(|e| format!("failed to initialize MP3 encoder: {e}"))?;

    let pcm: Vec<i16> = samples.iter().map(|&s| f32_to_i16(s)).collect();
    let mut out = Vec::with_capacity(mp3lame_encoder::max_required_buffer_size(pcm.len()) + 7200);

    if channels == 1 {
        encoder
            .encode_to_vec(MonoPcm(&pcm), &mut out)
            .map_err(|e| format!("MP3 encoding failed: {e}"))?;
    } else {
        encoder
            .encode_to_vec(
                DualPcm {
                    left: &pcm,
                    right: &pcm,
                },
                &mut out,
            )
            .map_err(|e| format!("MP3 encoding failed: {e}"))?;
    }

    out.reserve(7200);
    encoder
        .flush_to_vec::<FlushNoGap>(&mut out)
        .map_err(|e| format!("MP3 flush failed: {e}"))?;

    std::fs::write(path, &out).map_err(|e| format!("failed to write MP3 {}: {e}", path.display()))
}

fn parse_mp3_bitrate(raw: &str) -> Result<Bitrate, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let stripped = trimmed.strip_suffix("bps").unwrap_or(&trimmed).trim();
    let kbps: u32 = if let Some(k) = stripped.strip_suffix('k') {
        k.trim()
            .parse::<f64>()
            .map_err(|_| format!("invalid MP3 bitrate: {raw:?}"))?
            .round() as u32
    } else {
        let val = stripped
            .parse::<u32>()
            .map_err(|_| format!("invalid MP3 bitrate: {raw:?}"))?;
        if val >= 1000 {
            (val + 500) / 1000
        } else {
            val
        }
    };

    const TABLE: &[(u32, Bitrate)] = &[
        (8, Bitrate::Kbps8),
        (16, Bitrate::Kbps16),
        (24, Bitrate::Kbps24),
        (32, Bitrate::Kbps32),
        (40, Bitrate::Kbps40),
        (48, Bitrate::Kbps48),
        (64, Bitrate::Kbps64),
        (80, Bitrate::Kbps80),
        (96, Bitrate::Kbps96),
        (112, Bitrate::Kbps112),
        (128, Bitrate::Kbps128),
        (160, Bitrate::Kbps160),
        (192, Bitrate::Kbps192),
        (224, Bitrate::Kbps224),
        (256, Bitrate::Kbps256),
        (320, Bitrate::Kbps320),
    ];

    let (_, best) = TABLE
        .iter()
        .min_by_key(|(rate, _)| rate.abs_diff(kbps))
        .expect("bitrate table is non-empty");
    Ok(*best)
}

#[cfg(test)]
mod tests;
