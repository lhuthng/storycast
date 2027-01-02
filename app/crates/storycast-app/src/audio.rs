//! Shared singleton audio playback controller with scoped queues and `rodio` backend.

use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

mod score_source;

use rodio::cpal::traits::HostTrait;
use rodio::DeviceTrait;

/// Queue scope determining what Prev / Next steps through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackScope {
    Chapters,
    ChapterSegments { chapter_id: String },
    CharacterSegments { character_id: String },
    Audition,
}

/// One playable item in the shared playback queue.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackTrack {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub audio_hash: Option<String>,
    pub local_path: Option<PathBuf>,
    pub duration: Option<Duration>,
}

/// Active ordered playlist owned by `PlayerController`.
#[derive(Debug, Clone)]
pub struct PlaybackQueue {
    pub scope: PlaybackScope,
    pub tracks: Vec<PlaybackTrack>,
    pub index: usize,
}

/// Playback snapshot shown in the persistent bottom mini-player bar and segment rows.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnapshot {
    pub active_key: Option<String>,
    pub loading: bool,
    pub title: String,
    pub subtitle: String,
    pub source_path: Option<PathBuf>,
    pub playing: bool,
    pub speed: f32,
    pub auto_play: bool,
    pub live_score: bool,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub error: Option<String>,
    pub has_prev: bool,
    pub has_next: bool,
    pub queue_label: Option<String>,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            active_key: None,
            loading: false,
            title: "Nothing playing".to_owned(),
            subtitle: "Select a voice, SFX, segment, or chapter to preview".to_owned(),
            source_path: None,
            playing: false,
            speed: 1.0,
            auto_play: false,
            live_score: false,
            position: Duration::ZERO,
            duration: None,
            error: None,
            has_prev: false,
            has_next: false,
            queue_label: None,
        }
    }
}

/// Result of one player tick.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlayerTick {
    pub changed: bool,
    pub ended: bool,
}

enum AudioCmd {
    PlayFile {
        path: PathBuf,
        speed: f32,
    },
    PlayScore {
        score_bytes: Vec<u8>,
        base_url: String,
        auth_token: String,
        cache_dir: PathBuf,
        speed: f32,
    },
    Pause,
    Resume,
    Stop,
    Seek(Duration),
    Speed(f32),
}

enum AudioEvent {
    Error(String),
    Ended,
}

/// Shared UI-facing player controller with scoped queue and lazy `rodio` output thread.
pub struct PlayerController {
    state: PlayerSnapshot,
    queue: Option<PlaybackQueue>,
    request_gen: u64,
    score_active: bool,
    audio_tx: Option<Sender<AudioCmd>>,
    event_rx: Option<Receiver<AudioEvent>>,
    last_tick: Instant,
    last_ui_notify: Instant,
}

impl Default for PlayerController {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerController {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            state: PlayerSnapshot::default(),
            queue: None,
            request_gen: 0,
            score_active: false,
            audio_tx: None,
            event_rx: None,
            last_tick: now,
            last_ui_notify: now,
        }
    }

    pub fn snapshot(&self) -> &PlayerSnapshot {
        &self.state
    }

    pub fn is_visible(&self) -> bool {
        self.state.active_key.is_some() || self.state.title != "Nothing playing"
    }

    pub fn is_active_key(&self, key: &str) -> bool {
        self.state.active_key.as_deref() == Some(key)
    }

    pub fn is_loading_key(&self, key: &str) -> bool {
        self.is_active_key(key) && self.state.loading
    }

    /// Replaces the active queue and prepares `start_index` for playback.
    /// Returns `(request_gen, track)` so the caller can fetch its blob if `local_path` is `None`.
    pub fn start_queue(
        &mut self,
        scope: PlaybackScope,
        tracks: Vec<PlaybackTrack>,
        start_index: usize,
    ) -> Option<(u64, PlaybackTrack)> {
        if tracks.is_empty() {
            return None;
        }
        let idx = start_index.min(tracks.len() - 1);
        let track = tracks[idx].clone();
        self.queue = Some(PlaybackQueue {
            scope,
            tracks,
            index: idx,
        });
        let gen = self.begin_track(&track);
        Some((gen, track))
    }

    /// Steps to the previous or next item in the active queue.
    pub fn step_queue(&mut self, delta: isize) -> Option<(u64, PlaybackTrack)> {
        let queue = self.queue.as_mut()?;
        let next = queue.index as isize + delta;
        if next < 0 || (next as usize) >= queue.tracks.len() {
            return None;
        }
        queue.index = next as usize;
        let track = queue.tracks[queue.index].clone();
        let gen = self.begin_track(&track);
        Some((gen, track))
    }

    /// Resolves a pending async fetch for `gen`; ignores stale responses.
    pub fn finish_load(&mut self, gen: u64, path: PathBuf, duration: Option<Duration>) -> bool {
        if gen != self.request_gen {
            return false;
        }
        if let Some(dur) = duration {
            self.state.duration = Some(dur);
        }
        self.state.source_path = Some(path.clone());
        self.score_active = false;
        self.state.loading = false;
        self.state.playing = true;
        self.state.error = None;
        self.last_tick = Instant::now();
        self.last_ui_notify = self.last_tick;
        if path.is_file() {
            self.send_audio(AudioCmd::PlayFile {
                path,
                speed: self.state.speed,
            });
        }
        true
    }

    /// Resolves a pending `.sco` fetch for `gen` and starts live `ScoreSource` streaming.
    pub fn finish_load_score(
        &mut self,
        gen: u64,
        score_bytes: Vec<u8>,
        duration: Option<Duration>,
        base_url: String,
        auth_token: String,
        cache_dir: PathBuf,
    ) -> bool {
        if gen != self.request_gen {
            return false;
        }
        if let Some(dur) = duration {
            self.state.duration = Some(dur);
        }
        self.state.source_path = None;
        self.score_active = true;
        self.state.loading = false;
        self.state.playing = true;
        self.state.error = None;
        self.last_tick = Instant::now();
        self.last_ui_notify = self.last_tick;
        self.send_audio(AudioCmd::PlayScore {
            score_bytes,
            base_url,
            auth_token,
            cache_dir,
            speed: self.state.speed,
        });
        true
    }

    /// Fails a pending async fetch for `gen`; ignores stale errors.
    pub fn fail_load(&mut self, gen: u64, message: impl Into<String>) -> bool {
        if gen != self.request_gen {
            return false;
        }
        self.state.loading = false;
        self.state.playing = false;
        self.state.error = Some(message.into());
        true
    }

    /// Loads metadata and (when `path` exists on disk) starts real `rodio` playback.
    #[cfg(test)]
    pub fn load_track(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        path: Option<PathBuf>,
        duration: Option<Duration>,
    ) {
        let title = title.into();
        let subtitle = subtitle.into();
        let track = PlaybackTrack {
            key: format!("direct:{title}"),
            title,
            subtitle,
            audio_hash: None,
            local_path: path,
            duration,
        };
        self.queue = Some(PlaybackQueue {
            scope: PlaybackScope::Audition,
            tracks: vec![track.clone()],
            index: 0,
        });
        self.begin_track(&track);
    }

    fn begin_track(&mut self, track: &PlaybackTrack) -> u64 {
        self.request_gen = self.request_gen.wrapping_add(1);
        let use_live = self.state.live_score && track.key.starts_with("chapter:");
        self.score_active = false;
        self.state.active_key = Some(track.key.clone());
        self.state.title = track.title.clone();
        self.state.subtitle = track.subtitle.clone();
        self.state.source_path = if use_live {
            None
        } else {
            track.local_path.clone()
        };
        self.state.duration = track.duration;
        self.state.position = Duration::ZERO;
        self.state.loading = use_live || track.local_path.is_none();
        self.state.playing = !use_live && track.local_path.is_some();
        self.state.error = None;
        self.sync_queue_meta();
        self.last_tick = Instant::now();
        self.last_ui_notify = self.last_tick;

        if !use_live {
            if let Some(p) = &track.local_path {
                if p.is_file() {
                    self.send_audio(AudioCmd::PlayFile {
                        path: p.clone(),
                        speed: self.state.speed,
                    });
                }
            } else if let Some(tx) = &self.audio_tx {
                let _ = tx.send(AudioCmd::Stop);
            }
        } else if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Stop);
        }
        self.request_gen
    }

    fn sync_queue_meta(&mut self) {
        if let Some(q) = &self.queue {
            let total = q.tracks.len();
            self.state.has_prev = q.index > 0;
            self.state.has_next = q.index + 1 < total;
            self.state.queue_label = if total > 1 {
                let prefix = match q.scope {
                    PlaybackScope::Chapters => "Ch",
                    PlaybackScope::ChapterSegments { .. }
                    | PlaybackScope::CharacterSegments { .. } => "Seg",
                    PlaybackScope::Audition => "Clip",
                };
                Some(format!("{prefix} {}/{total}", q.index + 1))
            } else {
                None
            };
        } else {
            self.state.has_prev = false;
            self.state.has_next = false;
            self.state.queue_label = None;
        }
    }

    pub fn toggle_play(&mut self) {
        if self.state.source_path.is_none() && !self.score_active {
            return;
        }
        self.state.playing = !self.state.playing;
        self.last_tick = Instant::now();
        self.last_ui_notify = self.last_tick;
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
        self.state.loading = false;
        self.state.position = Duration::ZERO;
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Stop);
        }
    }

    pub fn clear(&mut self) {
        self.request_gen = self.request_gen.wrapping_add(1);
        self.stop();
        self.queue = None;
        let auto_play = self.state.auto_play;
        let live_score = self.state.live_score;
        self.score_active = false;
        self.state = PlayerSnapshot {
            auto_play,
            live_score,
            ..PlayerSnapshot::default()
        };
    }

    /// Advances playback clock and drains `rodio` events; throttles UI redraws to ~5 Hz.
    pub fn tick(&mut self) -> PlayerTick {
        let (mut changed, ended) = self.drain_events();
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick);
        self.last_tick = now;
        if !self.state.playing || self.state.source_path.is_none() {
            return PlayerTick { changed, ended };
        }
        let step = dt.as_secs_f64() * (self.state.speed as f64);
        let next = self.state.position.as_secs_f64() + step;
        if let Some(dur) = self.state.duration {
            if next >= dur.as_secs_f64() {
                self.state.position = dur;
                self.state.playing = false;
                self.last_ui_notify = now;
                return PlayerTick {
                    changed: true,
                    ended: true,
                };
            }
        }
        self.state.position = Duration::from_secs_f64(next);
        if now.duration_since(self.last_ui_notify) >= Duration::from_millis(200) {
            self.last_ui_notify = now;
            changed = true;
        }
        PlayerTick { changed, ended }
    }

    fn drain_events(&mut self) -> (bool, bool) {
        let mut changed = false;
        let mut ended = false;
        if let Some(rx) = &self.event_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    AudioEvent::Error(msg) => {
                        self.state.playing = false;
                        self.state.loading = false;
                        self.state.error = Some(msg);
                        changed = true;
                    }
                    AudioEvent::Ended => {
                        if self.state.playing {
                            if let Some(dur) = self.state.duration {
                                self.state.position = dur;
                            }
                            self.state.playing = false;
                            changed = true;
                            ended = true;
                        }
                    }
                }
            }
        }
        (changed, ended)
    }

    pub fn seek_to_ratio(&mut self, ratio: f64) {
        let Some(dur) = self.state.duration else {
            return;
        };
        let target = Duration::from_secs_f64(dur.as_secs_f64() * ratio.clamp(0.0, 1.0));
        self.state.position = target;
        self.last_tick = Instant::now();
        self.last_ui_notify = self.last_tick;
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Seek(target));
        }
    }

    #[cfg(test)]
    pub fn seek_by_secs(&mut self, delta: i64) {
        let cur = self.state.position.as_secs_f64();
        let mut next = (cur + delta as f64).max(0.0);
        if let Some(dur) = self.state.duration {
            next = next.min(dur.as_secs_f64());
        }
        self.state.position = Duration::from_secs_f64(next);
        self.last_tick = Instant::now();
        self.last_ui_notify = self.last_tick;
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

    pub fn toggle_auto_play(&mut self) {
        self.state.auto_play = !self.state.auto_play;
    }

    pub fn toggle_live_score(&mut self) -> bool {
        self.state.live_score = !self.state.live_score;
        self.state.live_score
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.state.playing = false;
        self.state.loading = false;
        self.state.error = Some(message.into());
    }

    fn send_audio(&mut self, cmd: AudioCmd) {
        if let Some(tx) = &self.audio_tx {
            if tx.send(cmd).is_ok() {
                return;
            }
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
    let mut track_active = false;

    loop {
        let recv = if track_active {
            rx.recv_timeout(Duration::from_millis(180))
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match recv {
            Ok(cmd) => match cmd {
                AudioCmd::PlayFile { path, speed } => {
                    player.stop();
                    player = rodio::Player::connect_new(sink.mixer());
                    player.set_speed(speed);
                    track_active = false;
                    let file = match File::open(&path) {
                        Ok(f) => f,
                        Err(e) => {
                            let _ =
                                ev_tx.send(AudioEvent::Error(format!("Audio open failed: {e}")));
                            continue;
                        }
                    };
                    match rodio::Decoder::try_from(file) {
                        Ok(source) => {
                            player.append(source);
                            player.play();
                            track_active = true;
                        }
                        Err(e) => {
                            let _ =
                                ev_tx.send(AudioEvent::Error(format!("Audio decode failed: {e}")));
                        }
                    }
                }
                AudioCmd::PlayScore {
                    score_bytes,
                    base_url,
                    auth_token,
                    cache_dir,
                    speed,
                } => {
                    player.stop();
                    player = rodio::Player::connect_new(sink.mixer());
                    player.set_speed(speed);
                    track_active = false;
                    match score_source::ScoreSource::new(
                        &score_bytes,
                        base_url,
                        auth_token,
                        cache_dir,
                    ) {
                        Ok(source) => {
                            player.append(source);
                            player.play();
                            track_active = true;
                        }
                        Err(e) => {
                            let _ = ev_tx.send(AudioEvent::Error(format!(
                                "Live score stream failed: {e}"
                            )));
                        }
                    }
                }
                AudioCmd::Pause => {
                    player.pause();
                    track_active = false;
                }
                AudioCmd::Resume => {
                    player.play();
                    track_active = !player.empty();
                }
                AudioCmd::Stop => {
                    player.stop();
                    track_active = false;
                }
                AudioCmd::Seek(pos) => {
                    let _ = player.try_seek(pos);
                }
                AudioCmd::Speed(speed) => player.set_speed(speed),
            },
            Err(RecvTimeoutError::Timeout) => {
                if track_active && player.empty() {
                    track_active = false;
                    let _ = ev_tx.send(AudioEvent::Ended);
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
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
        assert!(p.snapshot().loading);
        assert!(!p.tick().changed);
        assert_eq!(p.snapshot().position, Duration::ZERO);
    }

    #[test]
    fn queue_steps_prev_and_next_and_guards_stale_fetches() {
        let mut p = PlayerController::new();
        let tracks = vec![
            PlaybackTrack {
                key: "seg:1:1".to_owned(),
                title: "Line 1".to_owned(),
                subtitle: "Hello".to_owned(),
                audio_hash: Some("h1".to_owned()),
                local_path: None,
                duration: Some(Duration::from_secs(3)),
            },
            PlaybackTrack {
                key: "seg:1:2".to_owned(),
                title: "Line 2".to_owned(),
                subtitle: "World".to_owned(),
                audio_hash: Some("h2".to_owned()),
                local_path: None,
                duration: Some(Duration::from_secs(4)),
            },
        ];
        let (g1, _) = p
            .start_queue(
                PlaybackScope::ChapterSegments {
                    chapter_id: "1".to_owned(),
                },
                tracks,
                0,
            )
            .unwrap();
        assert!(!p.snapshot().has_prev);
        assert!(p.snapshot().has_next);
        assert_eq!(p.snapshot().queue_label.as_deref(), Some("Seg 1/2"));

        let (g2, next) = p.step_queue(1).unwrap();
        assert_eq!(next.key, "seg:1:2");
        assert!(p.snapshot().has_prev);
        assert!(!p.snapshot().has_next);
        // Stale response from g1 must be ignored.
        assert!(!p.finish_load(g1, PathBuf::from("stale.wav"), None));
        assert!(p.finish_load(g2, PathBuf::from("current.wav"), None));
    }

    #[test]
    fn auto_play_defaults_off_and_toggles() {
        let mut p = PlayerController::new();
        assert!(!p.snapshot().auto_play);
        p.toggle_auto_play();
        assert!(p.snapshot().auto_play);
        p.clear();
        assert!(p.snapshot().auto_play);
        p.toggle_auto_play();
        assert!(!p.snapshot().auto_play);
    }

    #[test]
    #[ignore = "requires local audio output device"]
    fn open_output_sink_succeeds_on_host() {
        let sink = open_output_sink().expect("should open default or fallback output sink");
        let _ = sink.config();
    }
}
