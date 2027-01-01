//! Configurable final mix output encoding settings (`mix.output`).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Supported chapter output container/codec formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MixOutputFormat {
    #[default]
    Mp3,
    M4a,
    Ogg,
    Flac,
    Wav,
}

impl MixOutputFormat {
    /// File extension without leading dot.
    pub fn ext(self) -> &'static str {
        match self {
            MixOutputFormat::Mp3 => "mp3",
            MixOutputFormat::M4a => "m4a",
            MixOutputFormat::Ogg => "ogg",
            MixOutputFormat::Flac => "flac",
            MixOutputFormat::Wav => "wav",
        }
    }

    /// FFmpeg audio encoder name (`-c:a`).
    pub fn ffmpeg_codec(self) -> &'static str {
        match self {
            MixOutputFormat::Mp3 => "libmp3lame",
            MixOutputFormat::M4a => "aac",
            MixOutputFormat::Ogg => "libopus",
            MixOutputFormat::Flac => "flac",
            MixOutputFormat::Wav => "pcm_s16le",
        }
    }

    /// Whether this format accepts a `-b:a` bitrate argument.
    pub fn uses_bitrate(self) -> bool {
        matches!(
            self,
            MixOutputFormat::Mp3 | MixOutputFormat::M4a | MixOutputFormat::Ogg
        )
    }
}

/// Encoder quality preset shared by chapter output (`mix.output`) and
/// speech segment storage (`speak.audio`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MixOutputQuality {
    Fast,
    #[default]
    Balanced,
    Best,
}

/// Output audio encoding configuration under workspace `mix.output`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixOutputConfig {
    #[serde(default)]
    pub format: MixOutputFormat,
    #[serde(default)]
    pub quality: MixOutputQuality,
    #[serde(default = "default_bitrate")]
    pub bitrate: String,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
    #[serde(default = "default_channels")]
    pub channels: u8,
}

fn default_bitrate() -> String {
    "48k".to_owned()
}

fn default_sample_rate() -> u32 {
    48_000
}

fn default_channels() -> u8 {
    1
}

impl Default for MixOutputConfig {
    fn default() -> Self {
        Self {
            format: MixOutputFormat::Mp3,
            quality: MixOutputQuality::Balanced,
            bitrate: default_bitrate(),
            sample_rate: default_sample_rate(),
            channels: default_channels(),
        }
    }
}

impl MixOutputConfig {
    /// Parses `mix.output` from a workspace settings JSON value, falling back to
    /// defaults when absent.
    pub fn from_settings_value(value: Option<&Value>) -> Result<Self> {
        let cfg = match value {
            Some(v) if !v.is_null() => serde_json::from_value::<Self>(v.clone())?,
            _ => Self::default(),
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validates ranges so bad settings fail fast before invoking `ffmpeg`.
    pub fn validate(&self) -> Result<()> {
        if !(8_000..=192_000).contains(&self.sample_rate) {
            bail!(
                "mix.output.sample_rate {} must be between 8000 and 192000",
                self.sample_rate
            );
        }
        if !matches!(self.channels, 1 | 2) {
            bail!("mix.output.channels {} must be 1 or 2", self.channels);
        }
        if self.format.uses_bitrate() && self.bitrate.trim().is_empty() {
            bail!("mix.output.bitrate cannot be empty for {}", self.format.ext());
        }
        Ok(())
    }
}

/// Supported storage formats for rendered speech segments (`speak.audio`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SegmentAudioFormat {
    #[default]
    Wav,
    Flac,
    Mp3,
}

impl SegmentAudioFormat {
    /// File extension / `Take.format` value without leading dot.
    pub fn ext(self) -> &'static str {
        match self {
            SegmentAudioFormat::Wav => "wav",
            SegmentAudioFormat::Flac => "flac",
            SegmentAudioFormat::Mp3 => "mp3",
        }
    }
}

fn default_segment_bitrate() -> String {
    "96k".to_owned()
}

/// Speech segment storage configuration under workspace `speak.audio`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentAudioConfig {
    #[serde(default)]
    pub format: SegmentAudioFormat,
    #[serde(default)]
    pub quality: MixOutputQuality,
    #[serde(default = "default_segment_bitrate")]
    pub bitrate: String,
    #[serde(default)]
    pub sample_rate: Option<u32>,
}

impl Default for SegmentAudioConfig {
    fn default() -> Self {
        Self {
            format: SegmentAudioFormat::Wav,
            quality: MixOutputQuality::Balanced,
            bitrate: default_segment_bitrate(),
            sample_rate: None,
        }
    }
}

impl SegmentAudioConfig {
    /// Parses `speak.audio` from a workspace settings JSON value, falling back to
    /// defaults when absent.
    pub fn from_settings_value(value: Option<&Value>) -> Result<Self> {
        let cfg = match value {
            Some(v) if !v.is_null() => serde_json::from_value::<Self>(v.clone())?,
            _ => Self::default(),
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Whether stored takes need re-encoding beyond the raw TTS WAV bytes.
    pub fn needs_transcode(&self) -> bool {
        self.format != SegmentAudioFormat::Wav || self.sample_rate.is_some()
    }

    /// Validates ranges so bad settings fail fast before encoding segments.
    pub fn validate(&self) -> Result<()> {
        if let Some(sr) = self.sample_rate {
            if !(8_000..=192_000).contains(&sr) {
                bail!("speak.audio.sample_rate {sr} must be between 8000 and 192000");
            }
        }
        if self.format == SegmentAudioFormat::Mp3 && self.bitrate.trim().is_empty() {
            bail!("speak.audio.bitrate cannot be empty for mp3");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_match_legacy_mp3_48k_mono() {
        let cfg = MixOutputConfig::from_settings_value(None).unwrap();
        assert_eq!(cfg.format, MixOutputFormat::Mp3);
        assert_eq!(cfg.bitrate, "48k");
        assert_eq!(cfg.sample_rate, 48_000);
        assert_eq!(cfg.channels, 1);
    }

    #[test]
    fn custom_output_format_validates() {
        let cfg = MixOutputConfig::from_settings_value(Some(&json!({
            "format": "m4a",
            "bitrate": "128k",
            "sample_rate": 44100,
            "channels": 2
        })))
        .unwrap();
        assert_eq!(cfg.format.ext(), "m4a");
        assert_eq!(cfg.format.ffmpeg_codec(), "aac");
        assert_eq!(cfg.channels, 2);
    }

    #[test]
    fn invalid_channels_rejected() {
        let err = MixOutputConfig::from_settings_value(Some(&json!({ "channels": 6 }))).unwrap_err();
        assert!(err.to_string().contains("channels"));
    }

    #[test]
    fn quality_and_segment_audio_defaults_and_overrides() {
        let out = MixOutputConfig::from_settings_value(Some(&json!({
            "format": "mp3",
            "quality": "best",
            "bitrate": "128k"
        })))
        .unwrap();
        assert_eq!(out.quality, MixOutputQuality::Best);

        let seg_default = SegmentAudioConfig::from_settings_value(None).unwrap();
        assert_eq!(seg_default.format, SegmentAudioFormat::Wav);
        assert!(!seg_default.needs_transcode());

        let seg_flac = SegmentAudioConfig::from_settings_value(Some(&json!({
            "format": "flac",
            "quality": "fast",
            "sample_rate": 24000
        })))
        .unwrap();
        assert_eq!(seg_flac.format, SegmentAudioFormat::Flac);
        assert_eq!(seg_flac.quality, MixOutputQuality::Fast);
        assert_eq!(seg_flac.sample_rate, Some(24_000));
        assert!(seg_flac.needs_transcode());
    }
}
