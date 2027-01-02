//! Shared singleton playback queue actions for chapters and dialogue segments.

use super::*;
use crate::audio::{PlaybackScope, PlaybackTrack};
use crate::client::{ChapterSummary, SegmentItem};
use std::time::Duration;

fn chapter_track(ch: &ChapterSummary, cache_dir: &std::path::Path) -> PlaybackTrack {
    let title = if ch.title.is_empty() {
        format!("#{}", ch.ordinal)
    } else {
        format!("#{} · {}", ch.ordinal, ch.title)
    };
    let subtitle = ch
        .group
        .clone()
        .unwrap_or_else(|| "Chapter Audio".to_owned());
    let local_path = ch
        .audio_hash
        .as_deref()
        .map(|h| cache_dir.join(format!("{h}.audio")))
        .filter(|p| p.is_file());
    PlaybackTrack {
        key: format!("chapter:{}", ch.id),
        title,
        subtitle,
        audio_hash: ch.audio_hash.clone(),
        local_path,
        duration: ch.duration.map(Duration::from_secs_f64),
    }
}

fn segment_track(seg: &SegmentItem, cache_dir: &std::path::Path) -> PlaybackTrack {
    let line_num = seg.line_id.rsplit(':').next().unwrap_or(&seg.line_id);
    let ch_name = if seg.chapter_title.is_empty() {
        format!("#{}", seg.chapter_ordinal)
    } else {
        format!("#{} · {}", seg.chapter_ordinal, seg.chapter_title)
    };
    let speaker = if seg.speaker_name.is_empty() {
        String::new()
    } else {
        format!(" · {}", seg.speaker_name)
    };
    let local_path = seg
        .audio_hash
        .as_deref()
        .map(|h| cache_dir.join(format!("{h}.audio")))
        .filter(|p| p.is_file());
    PlaybackTrack {
        key: format!("seg:{}:{}", seg.chapter_id, seg.line_id),
        title: format!("{ch_name} · Line {line_num}{speaker}"),
        subtitle: seg.text.clone(),
        audio_hash: seg.audio_hash.clone(),
        local_path,
        duration: seg.duration.map(Duration::from_secs_f64),
    }
}

impl StorycastApp {
    pub(crate) fn preview_cache_dir(&self) -> PathBuf {
        self.config.store_dir.join("cache").join("preview")
    }

    pub(crate) fn fetch_track_if_needed(&mut self, gen: u64, track: PlaybackTrack) {
        if self.player.snapshot().live_score {
            if let Some(chapter_id) = track.key.strip_prefix("chapter:") {
                let chapter_id = chapter_id.to_owned();
                let cache_dir = self.preview_cache_dir();
                let duration = track.duration;
                let started = self.spawn_conductor_task(move |client, tx| async move {
                    match client.fetch_chapter_score(&chapter_id).await {
                        Ok(score_bytes) => {
                            let _ = tx.send(UiUpdate::ScoreReady {
                                gen,
                                score_bytes,
                                duration,
                                base_url: client.base_url().to_owned(),
                                auth_token: client.auth_token().to_owned(),
                                cache_dir,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(UiUpdate::AudioFailed {
                                gen,
                                msg: format!(
                                    "No .sco score for chapter (re-mix or turn off Live): {e:#}"
                                ),
                            });
                        }
                    }
                });
                if !started {
                    self.player.fail_load(gen, "Conductor is offline.");
                }
                return;
            }
        }
        if track.local_path.is_some() {
            return;
        }
        let Some(hash_or_url) = track.audio_hash else {
            self.player.fail_load(gen, "No rendered audio available.");
            return;
        };
        let cache_dir = self.preview_cache_dir();
        let duration = track.duration;
        if hash_or_url.starts_with("http://") || hash_or_url.starts_with("https://") {
            let safe_name: String = hash_or_url
                .rsplit('/')
                .next()
                .unwrap_or("clip")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            let cached_path = cache_dir.join(format!("r2-{safe_name}.audio"));
            if cached_path.is_file() {
                self.player.finish_load(gen, cached_path, duration);
                return;
            }
            let tx = self.ui_tx.clone();
            self.rt.spawn(async move {
                let res = async {
                    let http = reqwest::Client::builder()
                        .timeout(Duration::from_secs(30))
                        .build()?;
                    let bytes = http
                        .get(&hash_or_url)
                        .send()
                        .await?
                        .error_for_status()?
                        .bytes()
                        .await?;
                    std::fs::create_dir_all(&cache_dir)?;
                    std::fs::write(&cached_path, &bytes)?;
                    Ok::<PathBuf, anyhow::Error>(cached_path)
                }
                .await;
                match res {
                    Ok(path) => {
                        let _ = tx.send(UiUpdate::AudioReady {
                            gen,
                            path,
                            duration,
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(UiUpdate::AudioFailed {
                            gen,
                            msg: format!("Pack audio fetch failed: {e:#}"),
                        });
                    }
                }
            });
            return;
        }
        let cached_path = cache_dir.join(format!("{hash_or_url}.audio"));
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.fetch_media_blob("audio", &hash_or_url).await {
                Ok(bytes) => {
                    if let Err(e) = std::fs::create_dir_all(&cache_dir)
                        .and_then(|_| std::fs::write(&cached_path, &bytes))
                    {
                        let _ = tx.send(UiUpdate::AudioFailed {
                            gen,
                            msg: format!("Audio cache write failed: {e}"),
                        });
                    } else {
                        let _ = tx.send(UiUpdate::AudioReady {
                            gen,
                            path: cached_path,
                            duration,
                        });
                    }
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::AudioFailed {
                        gen,
                        msg: format!("Audio fetch failed: {e:#}"),
                    });
                }
            }
        });
        if !started {
            self.player.fail_load(gen, "Conductor is offline.");
        }
    }

    /// Plays a chapter and populates the shared queue with all playable chapters (Prev/Next steps chapters).
    pub(crate) fn play_chapter_audio(&mut self, ch: ChapterSummary, cx: &mut Context<Self>) {
        let live_mode = self.player.snapshot().live_score;
        if ch.audio_hash.is_none() && !(live_mode && ch.mixed) {
            self.set_status(StatusTone::Info, "Chapter has no mixed audio yet.");
            cx.notify();
            return;
        }
        let key = format!("chapter:{}", ch.id);
        if self.player.is_active_key(&key) && !self.player.is_loading_key(&key) {
            self.player.toggle_play();
            cx.notify();
            return;
        }
        let cache_dir = self.preview_cache_dir();
        let tracks: Vec<PlaybackTrack> = self
            .snapshot
            .chapters
            .iter()
            .filter(|c| c.audio_hash.is_some())
            .map(|c| chapter_track(c, &cache_dir))
            .collect();
        let start_idx = tracks.iter().position(|t| t.key == key).unwrap_or(0);
        let tracks = if tracks.is_empty() {
            vec![chapter_track(&ch, &cache_dir)]
        } else {
            tracks
        };
        if let Some((gen, track)) = self
            .player
            .start_queue(PlaybackScope::Chapters, tracks, start_idx)
        {
            self.fetch_track_if_needed(gen, track);
        }
        cx.notify();
    }

    /// Plays a segment and populates the shared queue with segments in the given scope (Prev/Next steps segments).
    pub(crate) fn play_segment_in_scope(
        &mut self,
        scope: PlaybackScope,
        seg: SegmentItem,
        cx: &mut Context<Self>,
    ) {
        if seg.audio_hash.is_none() {
            self.set_status(StatusTone::Info, "Segment has no rendered audio yet.");
            cx.notify();
            return;
        }
        let key = format!("seg:{}:{}", seg.chapter_id, seg.line_id);
        if self.player.is_active_key(&key) && !self.player.is_loading_key(&key) {
            self.player.toggle_play();
            cx.notify();
            return;
        }
        let cache_dir = self.preview_cache_dir();
        let source_items: Vec<SegmentItem> = match &scope {
            PlaybackScope::ChapterSegments { chapter_id } => self
                .snapshot
                .composition_cache
                .get(chapter_id)
                .map(|c| c.items.clone())
                .unwrap_or_default(),
            PlaybackScope::CharacterSegments { character_id } => self
                .snapshot
                .segments
                .as_ref()
                .filter(|p| p.character_id == *character_id)
                .map(|p| p.items.clone())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut tracks: Vec<PlaybackTrack> = source_items
            .iter()
            .filter(|s| s.audio_hash.is_some())
            .map(|s| segment_track(s, &cache_dir))
            .collect();
        if !tracks.iter().any(|t| t.key == key) {
            tracks.push(segment_track(&seg, &cache_dir));
        }
        let start_idx = tracks.iter().position(|t| t.key == key).unwrap_or(0);
        if let Some((gen, track)) = self.player.start_queue(scope, tracks, start_idx) {
            self.fetch_track_if_needed(gen, track);
        }
        cx.notify();
    }

    pub(crate) fn play_pack_audio(
        &mut self,
        pack_key: String,
        file_path: String,
        cx: &mut Context<Self>,
    ) {
        let track_key = format!("pack:{pack_key}:{file_path}");
        if self.player.is_active_key(&track_key) && !self.player.is_loading_key(&track_key) {
            self.player.toggle_play();
            cx.notify();
            return;
        }
        let Some(detail) = self.pack_details.get(&pack_key) else {
            return;
        };
        let cache_dir = self.preview_cache_dir();
        let tracks: Vec<PlaybackTrack> = detail
            .files
            .iter()
            .filter(|f| crate::ui::packs::is_pack_audio_file(&f.path))
            .map(|f| {
                let title = f
                    .display_name
                    .clone()
                    .unwrap_or_else(|| f.path.clone());
                let subtitle = match (&f.mode, f.tags.is_empty()) {
                    (Some(m), false) => format!("{m} · {}", f.tags.join(", ")),
                    (Some(m), true) => format!("{} · {m}", detail.id),
                    (None, false) => f.tags.join(", "),
                    (None, true) => format!("{}/{}", detail.kind, detail.id),
                };
                let local_path = f
                    .local_path
                    .as_deref()
                    .map(PathBuf::from)
                    .filter(|p| p.is_file())
                    .or_else(|| {
                        let url = f.remote_url.as_deref()?;
                        let safe: String = url
                            .rsplit('/')
                            .next()
                            .unwrap_or("clip")
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                            .collect();
                        let p = cache_dir.join(format!("r2-{safe}.audio"));
                        p.is_file().then_some(p)
                    });
                PlaybackTrack {
                    key: format!("pack:{pack_key}:{}", f.path),
                    title,
                    subtitle,
                    audio_hash: f.remote_url.clone(),
                    local_path,
                    duration: f.duration.map(Duration::from_secs_f64),
                }
            })
            .collect();
        let start_idx = tracks.iter().position(|t| t.key == track_key).unwrap_or(0);
        if let Some((gen, track)) =
            self.player
                .start_queue(PlaybackScope::Audition, tracks, start_idx)
        {
            self.fetch_track_if_needed(gen, track);
        }
        cx.notify();
    }

    pub(crate) fn step_player_queue(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some((gen, track)) = self.player.step_queue(delta) {
            self.fetch_track_if_needed(gen, track);
            cx.notify();
        }
    }

}
