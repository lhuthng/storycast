//! Shared playback queues, chapter modals, retake, Cast Studio, Voice Studio, and Merge actions.

use super::*;
use crate::audio::{PlaybackScope, PlaybackTrack};
use crate::client::SegmentItem;
use crate::entity::SegmentRef;
use crate::state::{
    CastMergeModal, ChapterCompositionModal, ChapterStagesModal, VoiceStudioModal,
};
use sha2::Digest as _;
use std::time::Duration;

impl StorycastApp {
    // --- Chapter modals (lazy + cached) ---

    pub(crate) fn open_chapter_stages_modal(
        &mut self,
        chapter_id: String,
        ordinal: usize,
        cx: &mut Context<Self>,
    ) {
        let cached = self.snapshot.stages_cache.contains_key(&chapter_id);
        self.overlay = Some(Overlay::ChapterStages(ChapterStagesModal {
            chapter_id: chapter_id.clone(),
            ordinal,
            loading: !cached,
        }));
        if !cached {
            let epoch = self.refresh_epoch;
            let started = self.spawn_conductor_task(move |client, tx| async move {
                match client.chapter_stages(&chapter_id).await {
                    Ok(stages) => {
                        let _ = tx.send(UiUpdate::StagesLoaded { epoch, stages });
                    }
                    Err(e) => {
                        let _ = tx.send(UiUpdate::StagesFailed {
                            chapter_id,
                            msg: format!("Stages fetch failed: {e:#}"),
                        });
                    }
                }
            });
            if !started {
                if let Some(Overlay::ChapterStages(m)) = self.overlay.as_mut() {
                    m.loading = false;
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn open_chapter_composition_modal(
        &mut self,
        chapter_id: String,
        ordinal: usize,
        cx: &mut Context<Self>,
    ) {
        let cached = self.snapshot.composition_cache.contains_key(&chapter_id);
        self.overlay = Some(Overlay::ChapterComposition(ChapterCompositionModal {
            chapter_id: chapter_id.clone(),
            ordinal,
            loading: !cached,
        }));
        if !cached {
            let epoch = self.refresh_epoch;
            let started = self.spawn_conductor_task(move |client, tx| async move {
                match client.chapter_composition(&chapter_id).await {
                    Ok(composition) => {
                        let _ = tx.send(UiUpdate::CompositionLoaded { epoch, composition });
                    }
                    Err(e) => {
                        let _ = tx.send(UiUpdate::CompositionFailed {
                            chapter_id,
                            msg: format!("Composition fetch failed: {e:#}"),
                        });
                    }
                }
            });
            if !started {
                if let Some(Overlay::ChapterComposition(m)) = self.overlay.as_mut() {
                    m.loading = false;
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn retake_segment_action(
        &mut self,
        chapter_id: String,
        line_id: String,
        cx: &mut Context<Self>,
    ) {
        self.set_status(StatusTone::Working, "Revoking segment for retake…");
        let ch_task = chapter_id.clone();
        let line_task = line_id.clone();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.retake_segment(&ch_task, &line_task, true).await {
                Ok(_) => {
                    let _ = tx.send(UiUpdate::RetakeDone {
                        chapter_id: ch_task,
                        msg: "Segment revoked and queued for retake.".to_owned(),
                    });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Retake failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    // --- Cast Studio segments (cached per character) ---

    pub(crate) fn load_character_segments(
        &mut self,
        character_id: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_character_id = Some(character_id.clone());
        if let Some(cached) = self.snapshot.segments_cache.get(&character_id).cloned() {
            self.snapshot.segments = Some(cached);
            self.segments_loading = false;
            cx.notify();
            return;
        }
        self.snapshot.segments = None;
        self.segments_loading = true;
        let epoch = self.refresh_epoch;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.character_segments(&character_id, 0, 50).await {
                Ok(page) => {
                    let _ = tx.send(UiUpdate::SegmentsLoaded { epoch, page });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Segment fetch failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.segments_loading = false;
        }
        cx.notify();
    }

    pub(crate) fn load_more_segments(&mut self, cx: &mut Context<Self>) {
        let Some((cid, cursor)) = self
            .snapshot
            .segments
            .as_ref()
            .and_then(|p| p.next_cursor.map(|c| (p.character_id.clone(), c)))
        else {
            return;
        };
        let epoch = self.refresh_epoch;
        self.spawn_conductor_task(move |client, tx| async move {
            if let Ok(page) = client.character_segments(&cid, cursor, 50).await {
                let _ = tx.send(UiUpdate::SegmentsAppended { epoch, page });
            }
        });
        cx.notify();
    }

    // --- Voice Studio & Merge Modals ---

    pub(crate) fn open_voice_studio_for_character(
        &mut self,
        character_id: String,
        cx: &mut Context<Self>,
    ) {
        self.ensure_voices_loaded();
        let ch = self
            .snapshot
            .characters
            .iter()
            .find(|c| c.id == character_id);
        let name = ch
            .map(|c| c.name.clone())
            .unwrap_or_else(|| character_id.clone());
        let current_voice = ch.and_then(|c| c.voice.clone());
        let sample_segment = self
            .snapshot
            .segments
            .as_ref()
            .filter(|p| p.character_id == character_id)
            .and_then(|p| {
                p.items
                    .iter()
                    .find(|s| s.audio_hash.is_some())
                    .or_else(|| p.items.first())
                    .cloned()
            })
            .or_else(|| {
                self.snapshot
                    .segments_cache
                    .get(&character_id)
                    .and_then(|p| p.items.first().cloned())
            });
        let initial_pack = current_voice
            .as_deref()
            .and_then(|v| self.snapshot.voices.iter().find(|info| info.id == v))
            .map(|info| info.pack.clone())
            .or_else(|| self.snapshot.voices.first().map(|v| v.pack.clone()));

        self.overlay = Some(Overlay::VoiceStudio(Box::new(VoiceStudioModal {
            character_id: Some(character_id),
            character_name: name,
            current_voice,
            sample_segment,
            selected_pack: initial_pack,
            selected_voice: None,
            impact: None,
            loading_impact: false,
        })));
        cx.notify();
    }

    pub(crate) fn open_voice_studio_for_segment(
        &mut self,
        seg: SegmentRef,
        cx: &mut Context<Self>,
    ) {
        self.ensure_voices_loaded();
        let matched_char = self
            .snapshot
            .characters
            .iter()
            .find(|c| c.id == seg.speaker || c.name == seg.speaker_name)
            .cloned();
        let character_id = matched_char.as_ref().map(|c| c.id.clone()).or_else(|| {
            if !seg.speaker.is_empty() && !seg.speaker.starts_with("anon:") {
                Some(seg.speaker.clone())
            } else {
                None
            }
        });
        let character_name = matched_char
            .as_ref()
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| {
                if seg.speaker_name.is_empty() {
                    "Speaker".to_owned()
                } else {
                    seg.speaker_name.clone()
                }
            });
        let current_voice = seg
            .voice
            .clone()
            .or_else(|| matched_char.and_then(|c| c.voice));
        let initial_pack = current_voice
            .as_deref()
            .and_then(|v| self.snapshot.voices.iter().find(|info| info.id == v))
            .map(|info| info.pack.clone())
            .or_else(|| self.snapshot.voices.first().map(|v| v.pack.clone()));
        let sample = SegmentItem {
            chapter_id: seg.chapter_id,
            chapter_ordinal: seg.chapter_ordinal,
            chapter_title: seg.chapter_title,
            line_id: seg.line_id,
            speaker: seg.speaker,
            speaker_name: seg.speaker_name,
            voice: current_voice.clone(),
            text: seg.text,
            mood: Vec::new(),
            audio_hash: seg.audio_hash,
            duration: seg.duration,
            stale: false,
        };
        self.overlay = Some(Overlay::VoiceStudio(Box::new(VoiceStudioModal {
            character_id,
            character_name,
            current_voice,
            sample_segment: Some(sample),
            selected_pack: initial_pack,
            selected_voice: None,
            impact: None,
            loading_impact: false,
        })));
        cx.notify();
    }

    pub(crate) fn voice_studio_play_original(&mut self, cx: &mut Context<Self>) {
        let Some(Overlay::VoiceStudio(m)) = &self.overlay else {
            return;
        };
        let Some(seg) = m.sample_segment.clone() else {
            return;
        };
        self.play_segment_in_scope(PlaybackScope::Audition, seg, cx);
    }

    pub(crate) fn voice_studio_try_selected(&mut self, cx: &mut Context<Self>) {
        let Some(Overlay::VoiceStudio(m)) = &self.overlay else {
            return;
        };
        let (Some(voice), Some(seg)) = (m.selected_voice.clone(), m.sample_segment.clone()) else {
            return;
        };
        self.audition_segment(voice, seg.chapter_id, seg.line_id, seg.text, cx);
    }

    pub(crate) fn voice_studio_preview_impact(&mut self, cx: &mut Context<Self>) {
        let Some(Overlay::VoiceStudio(m)) = self.overlay.as_mut() else {
            return;
        };
        let (Some(cid), Some(voice)) = (m.character_id.clone(), m.selected_voice.clone()) else {
            return;
        };
        m.loading_impact = true;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.replace_character_voice(&cid, &voice, true, true).await {
                Ok(impact) => {
                    let _ = tx.send(UiUpdate::VoiceStudioImpactReady {
                        character_id: cid,
                        voice,
                        impact,
                    });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Impact preview failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            if let Some(Overlay::VoiceStudio(m)) = self.overlay.as_mut() {
                m.loading_impact = false;
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_voice_replace(
        &mut self,
        character_id: String,
        voice: String,
        cx: &mut Context<Self>,
    ) {
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client
                .replace_character_voice(&character_id, &voice, true, false)
                .await
            {
                Ok(impact) => {
                    let _ = tx.send(UiUpdate::CastApplied(format!(
                        "Voice replaced ({} segment(s), {} chapter(s) invalidated).",
                        impact.affected_segments, impact.affected_chapters
                    )));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Voice replace failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn open_cast_merge_modal(&mut self, from_id: String, cx: &mut Context<Self>) {
        let from_name = self
            .snapshot
            .characters
            .iter()
            .find(|c| c.id == from_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| from_id.clone());
        self.overlay = Some(Overlay::CastMerge(CastMergeModal {
            from_id,
            from_name,
            selected_into: None,
            impact: None,
            loading_impact: false,
        }));
        cx.notify();
    }

    pub(crate) fn cast_merge_preview_impact(&mut self, cx: &mut Context<Self>) {
        let Some(Overlay::CastMerge(m)) = self.overlay.as_mut() else {
            return;
        };
        let Some(into_id) = m.selected_into.clone() else {
            return;
        };
        let from_id = m.from_id.clone();
        m.loading_impact = true;
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.merge_characters(&from_id, &into_id, true).await {
                Ok(impact) => {
                    let _ = tx.send(UiUpdate::CastMergeImpactReady {
                        from_id,
                        into_id,
                        impact,
                    });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Merge preview failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            if let Some(Overlay::CastMerge(m)) = self.overlay.as_mut() {
                m.loading_impact = false;
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_character_merge(
        &mut self,
        from: String,
        into: String,
        cx: &mut Context<Self>,
    ) {
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.merge_characters(&from, &into, false).await {
                Ok(impact) => {
                    let _ = tx.send(UiUpdate::CastApplied(format!(
                        "Merged character ({} segment(s), {} chapter(s) invalidated).",
                        impact.affected_segments, impact.affected_chapters
                    )));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Character merge failed: {e:#}"),
                    ));
                }
            }
        });
        if !started {
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    // --- Retry & Audition ---

    pub(crate) fn redo_chapter_from_action(
        &mut self,
        ch_id: String,
        ordinal: usize,
        from_step: String,
        cx: &mut Context<Self>,
    ) {
        if !self.snapshot.retrying_chapters.insert(ordinal) {
            return;
        }
        self.tooltips.clear();
        self.snapshot.stages_cache.remove(&ch_id);
        self.snapshot.composition_cache.remove(&ch_id);
        self.set_status(
            StatusTone::Working,
            format!("Redoing chapter #{ordinal} from {from_step}…"),
        );
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.retry_chapter_from(&ch_id, Some(&from_step)).await {
                Ok(()) => {
                    let _ = tx.send(UiUpdate::RetryFinished(ordinal));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::RetryFailed {
                        ordinal,
                        msg: format!("Redo #{ordinal} from {from_step} failed: {e:#}"),
                    });
                }
            }
        });
        if !started {
            self.snapshot.retrying_chapters.remove(&ordinal);
            self.set_status(StatusTone::Error, "Conductor is offline.");
        }
        cx.notify();
    }

    pub(crate) fn retry_chapter_action(
        &mut self,
        ch_id: String,
        ordinal: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.snapshot.retrying_chapters.insert(ordinal) {
            return;
        }
        self.snapshot.chapter_retry_errors.remove(&ordinal);
        self.snapshot.bump_chapters_version();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            match client.retry_chapter(&ch_id).await {
                Ok(()) => {
                    let _ = tx.send(UiUpdate::RetryFinished(ordinal));
                    let _ = tx.send(UiUpdate::RefreshConfigured);
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::RetryFailed {
                        ordinal,
                        msg: format!("Retry #{ordinal} failed: {e:#}"),
                    });
                }
            }
        });
        if !started {
            self.snapshot.retrying_chapters.remove(&ordinal);
            let msg = if self.snapshot.conductor_connecting || self.starting_conductor.is_some() {
                "Conductor is starting…"
            } else {
                "Conductor is offline."
            };
            self.set_status(StatusTone::Error, msg);
        }
        cx.notify();
    }

    pub(crate) fn retry_all_failed_action(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<(String, usize)> = self
            .snapshot
            .chapters
            .iter()
            .filter(|ch| self.snapshot.chapter_is_failed(ch))
            .map(|ch| (ch.id.clone(), ch.ordinal))
            .collect();
        if targets.is_empty() {
            return;
        }
        let ordinals: Vec<usize> = targets.iter().map(|(_, ordinal)| *ordinal).collect();
        for ordinal in &ordinals {
            if self.snapshot.retrying_chapters.insert(*ordinal) {
                self.snapshot.chapter_retry_errors.remove(ordinal);
            }
        }
        self.snapshot.bump_chapters_version();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let ids: Vec<String> = targets.iter().map(|(id, _)| id.clone()).collect();
            match client.retry_failed(&ids).await {
                Ok(()) => {
                    for (_, ordinal) in &targets {
                        let _ = tx.send(UiUpdate::RetryFinished(*ordinal));
                    }
                }
                Err(e) => {
                    for (_, ordinal) in &targets {
                        let _ = tx.send(UiUpdate::RetryFailed {
                            ordinal: *ordinal,
                            msg: format!("Retry #{ordinal} failed: {e:#}"),
                        });
                    }
                }
            }
            let _ = tx.send(UiUpdate::RefreshConfigured);
        });
        if !started {
            for ordinal in &ordinals {
                self.snapshot.retrying_chapters.remove(ordinal);
            }
            let msg = if self.snapshot.conductor_connecting || self.starting_conductor.is_some() {
                "Conductor is starting…"
            } else {
                "Conductor is offline."
            };
            self.set_status(StatusTone::Error, msg);
        }
        cx.notify();
    }

    pub(crate) fn audition_segment(
        &mut self,
        voice: String,
        chapter_id: String,
        line_id: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let line_key = format!("{chapter_id}:{line_id}");
        if self.snapshot.audition_line.as_deref() == Some(line_key.as_str()) {
            return;
        }
        self.snapshot.audition_line = Some(line_key.clone());
        let track = PlaybackTrack {
            key: format!("audition:{voice}:{line_key}"),
            title: format!("Audition · {voice}"),
            subtitle: text.clone(),
            audio_hash: None,
            local_path: None,
            duration: None,
        };
        let Some((gen, _)) = self
            .player
            .start_queue(PlaybackScope::Audition, vec![track], 0)
        else {
            return;
        };
        let cache_dir = self.preview_cache_dir();
        let started = self.spawn_conductor_task(move |client, tx| async move {
            let request = crate::client::AuditionRequest {
                voice: voice.clone(),
                text: text.clone(),
                chapter: Some(chapter_id),
                line_id: Some(line_id),
            };
            match client.audition(&request).await {
                Ok(audio) => {
                    let mut hasher = sha2::Sha256::new();
                    hasher.update(&audio.bytes);
                    let digest: String = hasher
                        .finalize()
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect();
                    let path = cache_dir.join(format!("audition-{digest}.wav"));
                    if let Err(e) = std::fs::create_dir_all(&cache_dir)
                        .and_then(|_| std::fs::write(&path, &audio.bytes))
                    {
                        let _ = tx.send(UiUpdate::AuditionFailed {
                            line_key,
                            gen,
                            msg: format!("Audition cache write failed: {e}"),
                        });
                        return;
                    }
                    let _ = tx.send(UiUpdate::AuditionReady {
                        line_key,
                        gen,
                        path,
                        duration: audio.duration.map(Duration::from_secs_f64),
                    });
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::AuditionFailed {
                        line_key,
                        gen,
                        msg: format!("Audition failed: {e:#}"),
                    });
                }
            }
        });
        if !started {
            self.snapshot.audition_line = None;
            let msg = if self.snapshot.conductor_connecting || self.starting_conductor.is_some() {
                "Conductor is starting…"
            } else {
                "Conductor is offline."
            };
            self.player.fail_load(gen, msg);
            self.set_status(StatusTone::Error, msg);
        }
        cx.notify();
    }
}
