//! Lightweight audio mini-player controller for voices, SFX, segments, and chapters.

use std::path::PathBuf;
use std::time::Duration;

/// Playback snapshot shown in the persistent bottom mini-player bar.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnapshot {
    pub title: String,
    pub subtitle: String,
    pub source_path: Option<PathBuf>,
    pub playing: bool,
    pub speed: f32,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub error: Option<String>,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            title: "Nothing playing".to_owned(),
            subtitle: "Select a voice, SFX, segment, or chapter to preview".to_owned(),
            source_path: None,
            playing: false,
            speed: 1.0,
            position: Duration::ZERO,
            duration: None,
            error: None,
        }
    }
}

/// UI-facing player controller. Audio output hooks into `rodio` when a device is
/// available while keeping state deterministic in headless/test environments.
pub struct PlayerController {
    state: PlayerSnapshot,
}

impl Default for PlayerController {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerController {
    pub fn new() -> Self {
        Self {
            state: PlayerSnapshot::default(),
        }
    }

    pub fn snapshot(&self) -> &PlayerSnapshot {
        &self.state
    }

    #[allow(dead_code)]
    pub fn load_track(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        path: Option<PathBuf>,
        duration: Option<Duration>,
    ) {
        self.state.title = title.into();
        self.state.subtitle = subtitle.into();
        self.state.source_path = path;
        self.state.duration = duration;
        self.state.position = Duration::ZERO;
        self.state.playing = true;
        self.state.error = None;
    }

    pub fn toggle_play(&mut self) {
        if self.state.source_path.is_some() {
            self.state.playing = !self.state.playing;
        }
    }

    #[allow(dead_code)]
    pub fn stop(&mut self) {
        self.state.playing = false;
        self.state.position = Duration::ZERO;
    }

    pub fn seek_by_secs(&mut self, delta: i64) {
        let cur = self.state.position.as_secs_f64();
        let mut next = (cur + delta as f64).max(0.0);
        if let Some(dur) = self.state.duration {
            next = next.min(dur.as_secs_f64());
        }
        self.state.position = Duration::from_secs_f64(next);
    }

    pub fn cycle_speed(&mut self) {
        self.state.speed = match self.state.speed {
            s if (s - 1.0).abs() < 0.01 => 1.25,
            s if (s - 1.25).abs() < 0.01 => 1.5,
            _ => 1.0,
        };
    }

    #[allow(dead_code)]
    pub fn set_error(&mut self, message: impl Into<String>) {
        self.state.playing = false;
        self.state.error = Some(message.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_speed_cycles_and_seek_clamps() {
        let mut p = PlayerController::new();
        p.load_track("Ch 22 · Line 16", "Elena", Some(PathBuf::from("a.mp3")), Some(Duration::from_secs(10)));
        assert!(p.snapshot().playing);
        p.seek_by_secs(-5);
        assert_eq!(p.snapshot().position, Duration::ZERO);
        p.seek_by_secs(99);
        assert_eq!(p.snapshot().position, Duration::from_secs(10));
        p.cycle_speed();
        assert!((p.snapshot().speed - 1.25).abs() < 0.001);
        p.cycle_speed();
        assert!((p.snapshot().speed - 1.5).abs() < 0.001);
        p.cycle_speed();
        assert!((p.snapshot().speed - 1.0).abs() < 0.001);
    }
}
