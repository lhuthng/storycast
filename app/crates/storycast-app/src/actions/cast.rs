//! Chapter playback/retry and Cast Studio segment browsing, voice replacement, and merge.

use super::*;

impl StorycastApp {
    pub(crate) fn load_character_segments(
        &mut self,
        character_id: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_character_id = Some(character_id.clone());
        self.spawn_conductor_task(move |client, tx| async move {
            match client.character_segments(&character_id, 0, 50).await {
                Ok(page) => {
                    let _ = tx.send(UiUpdate::SegmentsLoaded(page));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Segment fetch failed: {e:#}"),
                    ));
                }
            }
        });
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
        self.spawn_conductor_task(move |client, tx| async move {
            if let Ok(page) = client.character_segments(&cid, cursor, 50).await {
                let _ = tx.send(UiUpdate::SegmentsAppended(page));
            }
        });
        cx.notify();
    }

    pub(crate) fn play_chapter_audio(
        &mut self,
        ch: crate::client::ChapterSummary,
        cx: &mut Context<Self>,
    ) {
        let Some(hash) = ch.audio_hash else {
            self.set_status(StatusTone::Info, "Chapter has no mixed audio yet.");
            cx.notify();
            return;
        };
        let title = if ch.title.is_empty() {
            format!("#{}", ch.ordinal)
        } else {
            format!("#{} · {}", ch.ordinal, ch.title)
        };
        let subtitle = ch.group.unwrap_or_else(|| "Chapter Audio".to_owned());
        let dur = ch.duration.map(std::time::Duration::from_secs_f64);
        self.play_blob_audio(hash, title, subtitle, dur, cx);
    }

    pub(crate) fn play_segment(&mut self, seg: crate::client::SegmentItem, cx: &mut Context<Self>) {
        let Some(hash) = seg.audio_hash else {
            self.set_status(StatusTone::Info, "Segment has no rendered audio yet.");
            cx.notify();
            return;
        };
        let line_num = seg
            .line_id
            .rsplit(':')
            .next()
            .unwrap_or(&seg.line_id);
        let ch_name = if seg.chapter_title.is_empty() {
            format!("#{}", seg.chapter_ordinal)
        } else {
            format!("#{} · {}", seg.chapter_ordinal, seg.chapter_title)
        };
        let title = format!("{ch_name} · Line {line_num}");
        let dur = seg.duration.map(std::time::Duration::from_secs_f64);
        self.play_blob_audio(hash, title, seg.text, dur, cx);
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
        let started = self.spawn_conductor_task(move |client, tx| async move {
            for (chapter_id, ordinal) in targets {
                match client.retry_chapter(&chapter_id).await {
                    Ok(()) => {
                        let _ = tx.send(UiUpdate::RetryFinished(ordinal));
                    }
                    Err(e) => {
                        let _ = tx.send(UiUpdate::RetryFailed {
                            ordinal,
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

    pub(crate) fn preview_voice_replace(
        &mut self,
        character_id: String,
        voice: String,
        cx: &mut Context<Self>,
    ) {
        self.cast_picker = None;
        self.spawn_conductor_task(move |client, tx| async move {
            match client
                .replace_character_voice(&character_id, &voice, true, true)
                .await
            {
                Ok(impact) => {
                    let _ = tx.send(UiUpdate::ImpactReady {
                        label: format!("Replace voice → {voice}"),
                        op: PendingCastOp::ReplaceVoice {
                            character_id,
                            voice,
                        },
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
        cx.notify();
    }

    pub(crate) fn preview_character_merge(
        &mut self,
        from: String,
        into: String,
        cx: &mut Context<Self>,
    ) {
        self.cast_picker = None;
        let into_name = self
            .snapshot
            .characters
            .iter()
            .find(|c| c.id == into)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| into.clone());
        self.spawn_conductor_task(move |client, tx| async move {
            match client.merge_characters(&from, &into, true).await {
                Ok(impact) => {
                    let _ = tx.send(UiUpdate::ImpactReady {
                        label: format!("Merge → {into_name}"),
                        op: PendingCastOp::Merge { from, into },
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
        cx.notify();
    }

    pub(crate) fn confirm_cast_impact(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.pending_cast_op.take() else {
            return;
        };
        self.spawn_conductor_task(move |client, tx| async move {
            let res = match op {
                PendingCastOp::ReplaceVoice {
                    character_id,
                    voice,
                } => {
                    client
                        .replace_character_voice(&character_id, &voice, true, false)
                        .await
                }
                PendingCastOp::Merge { from, into } => {
                    client.merge_characters(&from, &into, false).await
                }
            };
            match res {
                Ok(impact) => {
                    let _ = tx.send(UiUpdate::CastApplied(format!(
                        "Applied cast change ({} segment(s), {} chapter(s)).",
                        impact.affected_segments, impact.affected_chapters
                    )));
                }
                Err(e) => {
                    let _ = tx.send(UiUpdate::Status(
                        StatusTone::Error,
                        format!("Cast mutation failed: {e:#}"),
                    ));
                }
            }
        });
        cx.notify();
    }
}
