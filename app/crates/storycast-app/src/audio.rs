//! Audio mini-player controller backed by `rodio` on a dedicated thread.

use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rodio::cpal::traits::HostTrait;
use rodio::DeviceTrait;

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

enum AudioCmd {
    PlayFile { path: PathBuf, speed: f32 },
    Pause,
    Resume,
    Stop,
    Seek(Duration),
    Speed(f32),
}

enum AudioEvent {
    Error(String),
}

/// UI-facing player controller with lazy `rodio` output thread.
pub struct PlayerController {
    state: PlayerSnapshot,
    audio_tx: Option<Sender<AudioCmd>>,
    event_rx: Option<Receiver<AudioEvent>>,
    last_tick: Instant,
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
            audio_tx: None,
            event_rx: None,
            last_tick: Instant::now(),
        }
    }

    pub fn snapshot(&self) -> &PlayerSnapshot {
        &self.state
    }

    /// Loads metadata and (when `path` exists on disk) starts real `rodio` playback.
    pub fn load_track(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        path: Option<PathBuf>,
        duration: Option<Duration>,
    ) {
        self.state.title = title.into();
        self.state.subtitle = subtitle.into();
        self.state.source_path = path.clone();
        self.state.duration = duration;
        self.state.position = Duration::ZERO;
        self.state.playing = path.is_some();
        self.state.error = None;
        self.last_tick = Instant::now();

        if let Some(p) = path {
            if p.is_file() {
                self.send_audio(AudioCmd::PlayFile {
                    path: p,
                    speed: self.state.speed,
                });
            }
        }
    }

    pub fn toggle_play(&mut self) {
        if self.state.source_path.is_none() {
            return;
        }
        self.state.playing = !self.state.playing;
        self.last_tick = Instant::now();
        let cmd = if self.state.playing {
            AudioCmd::Resume
        } else {
            AudioCmd::Pause
        };
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(cmd);
        }
    }

    pub fn stop(&mut self) {
        self.state.playing = false;
        self.state.position = Duration::ZERO;
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Stop);
        }
    }

    pub fn clear(&mut self) {
        self.stop();
        self.state = PlayerSnapshot::default();
    }

    /// Advances the visible playback clock while playing. Returns `true` when updated.
    pub fn tick(&mut self) -> bool {
        let mut changed = self.drain_events();
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick);
        self.last_tick = now;
        if !self.state.playing || self.state.source_path.is_none() {
            return changed;
        }
        let step = dt.as_secs_f64() * (self.state.speed as f64);
        let next = self.state.position.as_secs_f64() + step;
        if let Some(dur) = self.state.duration {
            if next >= dur.as_secs_f64() {
                self.state.position = dur;
                self.state.playing = false;
                return true;
            }
        }
        self.state.position = Duration::from_secs_f64(next);
        changed = true;
        changed
    }

    fn drain_events(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.event_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    AudioEvent::Error(msg) => {
                        self.state.playing = false;
                        self.state.error = Some(msg);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub fn seek_to_ratio(&mut self, ratio: f64) {
        let Some(dur) = self.state.duration else {
            return;
        };
        let target = Duration::from_secs_f64(dur.as_secs_f64() * ratio.clamp(0.0, 1.0));
        self.state.position = target;
        self.last_tick = Instant::now();
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Seek(target));
        }
    }

    pub fn seek_by_secs(&mut self, delta: i64) {
        let cur = self.state.position.as_secs_f64();
        let mut next = (cur + delta as f64).max(0.0);
        if let Some(dur) = self.state.duration {
            next = next.min(dur.as_secs_f64());
        }
        self.state.position = Duration::from_secs_f64(next);
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Seek(self.state.position));
        }
    }

    pub fn cycle_speed(&mut self) {
        self.state.speed = match self.state.speed {
            s if (s - 1.0).abs() < 0.01 => 1.25,
            s if (s - 1.25).abs() < 0.01 => 1.5,
            _ => 1.0,
        };
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Speed(self.state.speed));
        }
    }

    #[allow(dead_code)]
    pub fn set_error(&mut self, message: impl Into<String>) {
        self.state.playing = false;
        self.state.error = Some(message.into());
    }

    fn send_audio(&mut self, cmd: AudioCmd) {
        if let Some(tx) = &self.audio_tx {
            if tx.send(cmd).is_ok() {
                return;
            }
            // Audio thread exited; clear stale channels before respawning.
            self.drain_events();
            self.audio_tx = None;
            self.event_rx = None;
            self.set_error("Audio output stopped unexpectedly. Click Play to retry.");
            return;
        }
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let (ev_tx, ev_rx) = mpsc::channel::<AudioEvent>();
        let spawned = thread::Builder::new()
            .name("storycast-audio".to_owned())
            .spawn(move || run_audio_thread(rx, ev_tx));
        match spawned {
            Ok(_) => {
                if tx.send(cmd).is_ok() {
                    self.audio_tx = Some(tx);
                    self.event_rx = Some(ev_rx);
                } else {
                    self.set_error("Audio thread exited immediately.");
                }
            }
            Err(e) => {
                self.set_error(format!("Audio thread failed: {e}"));
            }
        }
    }
}

fn open_output_sink() -> Result<rodio::stream::MixerDeviceSink, rodio::stream::DeviceSinkError> {
    let first_err = match rodio::DeviceSinkBuilder::open_default_sink() {
        Ok(sink) => return Ok(sink),
        Err(e) => e,
    };
    // Some CoreAudio/Bluetooth devices cap buffer sizes below rodio's default (e.g. 14..=1024).
    let mut devices = Vec::new();
    let host = rodio::cpal::default_host();
    if let Some(default_dev) = host.default_output_device() {
        devices.push(default_dev);
    }
    if let Ok(list) = host.output_devices() {
        for dev in list {
            if dev
                .description()
                .map(|d| d.driver().is_some_and(|drv| drv != "null"))
                .unwrap_or(false)
            {
                devices.push(dev);
            }
        }
    }
    for device in devices {
        for size in [1024_u32, 512, 256] {
            if let Ok(builder) = rodio::DeviceSinkBuilder::from_device(device.clone()) {
                if let Ok(sink) = builder
                    .with_buffer_size(rodio::cpal::BufferSize::Fixed(size))
                    .open_stream()
                {
                    return Ok(sink);
                }
            }
        }
    }
    Err(first_err)
}

fn run_audio_thread(rx: Receiver<AudioCmd>, ev_tx: Sender<AudioEvent>) {
    let sink = match open_output_sink() {
        Ok(sink) => sink,
        Err(e) => {
            let _ = ev_tx.send(AudioEvent::Error(format!("Audio output error: {e}")));
            return;
        }
    };
    let mut player = rodio::Player::connect_new(sink.mixer());

    while let Ok(cmd) = rx.recv() {
        match cmd {
            AudioCmd::PlayFile { path, speed } => {
                player.stop();
                player = rodio::Player::connect_new(sink.mixer());
                player.set_speed(speed);
                let file = match File::open(&path) {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = ev_tx.send(AudioEvent::Error(format!("Audio open failed: {e}")));
                        continue;
                    }
                };
                match rodio::Decoder::try_from(file) {
                    Ok(source) => {
                        player.append(source);
                        player.play();
                    }
                    Err(e) => {
                        let _ = ev_tx.send(AudioEvent::Error(format!("Audio decode failed: {e}")));
                    }
                }
            }
            AudioCmd::Pause => player.pause(),
            AudioCmd::Resume => player.play(),
            AudioCmd::Stop => player.stop(),
            AudioCmd::Seek(pos) => {
                let _ = player.try_seek(pos);
            }
            AudioCmd::Speed(speed) => player.set_speed(speed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_speed_cycles_and_seek_clamps() {
        let mut p = PlayerController::new();
        p.load_track(
            "Ch 22 · Line 16",
            "Elena",
            Some(PathBuf::from("nonexistent-test-clip.mp3")),
            Some(Duration::from_secs(10)),
        );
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

    #[test]
    fn load_without_path_waits_before_playing() {
        let mut p = PlayerController::new();
        p.load_track("Ch 1", "Loading…", None, Some(Duration::from_secs(10)));
        assert!(!p.snapshot().playing);
        assert!(!p.tick());
        assert_eq!(p.snapshot().position, Duration::ZERO);
    }

    #[test]
    #[ignore = "requires local audio output device"]
    fn open_output_sink_succeeds_on_host() {
        let sink = open_output_sink().expect("should open default or fallback output sink");
        let _ = sink.config();
    }
}
