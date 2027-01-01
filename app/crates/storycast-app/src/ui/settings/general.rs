//! General settings: workspace range/crawl, store endpoints, preferences.

use super::*;
use crate::dispatch::AppAction;
use crate::launcher;
use crate::theme;
use crate::ui::widgets::{badge, panel_card, section_title};
use gpui::{div, prelude::*, px, AnyElement};

pub fn render(props: &SettingsProps<'_>) -> AnyElement {
    let cfg = props.cfg;
    let dispatch = props.dispatch.clone();
    let resolved = cfg.resolved_config();
    let bm_path = props.cached_bm_path;
    let cache_bytes = props.cached_preview_bytes;

    let mut root = div().flex().flex_col().gap(px(14.0));

    if props.has_workspace {
        let field_cb = |field: WorkspaceField| {
            dispatch.on_click(AppAction::FocusWsField(field))
        };
        root = root
            .child(section_title("WORKSPACE SETTINGS"))
            .child(
                panel_card()
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(10.0))
                            .child(workspace_field(
                                "ws-range-first",
                                "First chapter",
                                "1",
                                &props.ws_form.first,
                                props.ws_form.field == Some(WorkspaceField::First),
                                field_cb(WorkspaceField::First),
                            ))
                            .child(workspace_field(
                                "ws-range-last",
                                "Last chapter",
                                "End",
                                &props.ws_form.last,
                                props.ws_form.field == Some(WorkspaceField::Last),
                                field_cb(WorkspaceField::Last),
                            ))
                            .child(workspace_field(
                                "ws-crawl-ahead",
                                "Crawl ahead limit",
                                "5",
                                &props.ws_form.max_ahead,
                                props.ws_form.field == Some(WorkspaceField::MaxAhead),
                                field_cb(WorkspaceField::MaxAhead),
                            )),
                    )
                    .child(audio_settings_row(props.ws_form, &dispatch))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme::text_muted())
                                    .child(if props.ws_online {
                                        "0 = unlimited · saved to settings.json"
                                    } else {
                                        "Conductor offline"
                                    }),
                            )
                            .child(
                                div()
                                    .id("ws-settings-save")
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(if props.ws_online {
                                        theme::accent()
                                    } else {
                                        theme::bg_elevated()
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if props.ws_online {
                                        theme::bg_base()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .cursor_pointer()
                                    .on_click(dispatch.on_click(AppAction::SaveWorkspaceSettings))
                                    .child("Save"),
                            ),
                    ),
            );
    }

    root
        .child(section_title("SHARED STORE & ENDPOINTS"))
        .child(setting_row(
            "Shared Resource Root (Store)",
            &cfg.store_dir.display().to_string(),
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(badge("STORYCAST_HOME", theme::accent()))
                .child(
                    div()
                        .id("settings-change-store")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .hover(|s| s.bg(theme::bg_hover()))
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ChangeStoreFolder))
                        .child("Change…"),
                )
                .child(
                    div()
                        .id("settings-reveal-store")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::RevealStoreFolder))
                        .child("Reveal"),
                ),
        ))
        .child(setting_row(
            "Registry URL (R2)",
            &resolved.registry_url,
            badge("Read-only v1", theme::status_ok()),
        ))
        .child(setting_row(
            "Release Repository",
            &resolved.release_repo,
            badge("GitHub", theme::status_idle()),
        ))
        .child(setting_row(
            "Core Binary (bm)",
            bm_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Not found — check ~/.storycast/bin or PATH".to_owned())
                .as_str(),
            if bm_path.is_some() {
                badge("Found", theme::status_ok())
            } else {
                badge("Missing", theme::status_warn())
            },
        ))
        .child(setting_row(
            "Preview Cache",
            &launcher::format_bytes(cache_bytes),
            div()
                .id("settings-clear-cache")
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::border_strong())
                .text_size(px(11.0))
                .text_color(theme::text_primary())
                .cursor_pointer()
                .on_click(dispatch.on_click(AppAction::RequestConfirm(Box::new(
                    crate::ui::modal::ConfirmModalSpec {
                        title: "Clear preview audio cache?".to_owned(),
                        message: "Deletes cached chapter and audition audio files (they can be re-fetched).".to_owned(),
                        detail: Some(format!("Current size: {}", launcher::format_bytes(cache_bytes))),
                        confirm_label: "Clear Cache".to_owned(),
                        tone: crate::entity::Tone::Warn,
                        action: Box::new(AppAction::ClearPreviewCache),
                    },
                ))))
                .child("Clear Cache"),
        ))
        .child(section_title("DESKTOP PREFERENCES"))
        .child(
            panel_card()
                .p(px(14.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme::text_primary())
                                .child("Script Editor"),
                        ),
                )
                .child(
                    div()
                        .id("settings-editor-toggle")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::border_strong())
                        .text_size(px(12.0))
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::CycleEditor))
                        .child(cfg.editor.label().to_owned()),
                ),
        )
        .child(
            panel_card()
                .p(px(14.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme::text_primary())
                                .child("Keep Awake"),
                        ),
                )
                .child(
                    div()
                        .id("settings-keep-awake")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(if cfg.keep_awake {
                            theme::status_ok()
                        } else {
                            theme::bg_elevated()
                        })
                        .border_1()
                        .border_color(if cfg.keep_awake {
                            theme::status_ok()
                        } else {
                            theme::border()
                        })
                        .text_size(px(12.0))
                        .text_color(if cfg.keep_awake {
                            theme::bg_base()
                        } else {
                            theme::text_secondary()
                        })
                        .cursor_pointer()
                        .on_click(dispatch.on_click(AppAction::ToggleKeepAwake))
                        .child(if cfg.keep_awake { "On" } else { "Off" }),
                ),
        )
        .into_any_element()
}

fn workspace_field(
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    value: &str,
    focused: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let display = if value.is_empty() {
        if focused {
            "|".to_owned()
        } else {
            placeholder.to_owned()
        }
    } else if focused {
        format!("{value}|")
    } else {
        value.to_owned()
    };
    let color = if value.is_empty() && !focused {
        theme::text_muted()
    } else {
        theme::text_primary()
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(label),
        )
        .child(
            div()
                .id(id)
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(theme::bg_base())
                .border_1()
                .border_color(if focused {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .flex()
                .items_center()
                .overflow_hidden()
                .text_size(px(12.0))
                .text_color(color)
                .cursor_text()
                .on_click(on_click)
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(display),
                ),
        )
}

fn setting_row(title: &'static str, value: &str, right: impl IntoElement) -> impl IntoElement {
    panel_card()
        .p(px(14.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(theme::text_primary())
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_secondary())
                        .child(value.to_owned()),
                ),
        )
        .child(right)
}

fn pill_btn(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(5.0))
        .bg(if active {
            theme::accent()
        } else {
            theme::bg_elevated()
        })
        .border_1()
        .border_color(if active {
            theme::accent()
        } else {
            theme::border()
        })
        .text_size(px(11.0))
        .text_color(if active {
            theme::bg_base()
        } else {
            theme::text_secondary()
        })
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
}

fn audio_settings_row(form: &WorkspaceSettingsForm, dispatch: &Dispatch) -> impl IntoElement {
    use bm_protocol::{MixOutputFormat, MixOutputQuality, SegmentAudioFormat};

    let out_fmt_pills = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(pill_btn(
            "out-fmt-mp3",
            "mp3",
            form.out_format == MixOutputFormat::Mp3,
            dispatch.on_click(AppAction::SetMixOutputFormat(MixOutputFormat::Mp3)),
        ))
        .child(pill_btn(
            "out-fmt-flac",
            "flac",
            form.out_format == MixOutputFormat::Flac,
            dispatch.on_click(AppAction::SetMixOutputFormat(MixOutputFormat::Flac)),
        ))
        .child(pill_btn(
            "out-fmt-wav",
            "wav",
            form.out_format == MixOutputFormat::Wav,
            dispatch.on_click(AppAction::SetMixOutputFormat(MixOutputFormat::Wav)),
        ));

    let out_q_pills = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(pill_btn(
            "out-q-fast",
            "fast",
            form.out_quality == MixOutputQuality::Fast,
            dispatch.on_click(AppAction::SetMixOutputQuality(MixOutputQuality::Fast)),
        ))
        .child(pill_btn(
            "out-q-bal",
            "balanced",
            form.out_quality == MixOutputQuality::Balanced,
            dispatch.on_click(AppAction::SetMixOutputQuality(MixOutputQuality::Balanced)),
        ))
        .child(pill_btn(
            "out-q-best",
            "best",
            form.out_quality == MixOutputQuality::Best,
            dispatch.on_click(AppAction::SetMixOutputQuality(MixOutputQuality::Best)),
        ));

    let ch_pills = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(pill_btn(
            "out-ch-1",
            "mono",
            form.out_channels == 1,
            dispatch.on_click(AppAction::SetMixOutputChannels(1)),
        ))
        .child(pill_btn(
            "out-ch-2",
            "stereo",
            form.out_channels == 2,
            dispatch.on_click(AppAction::SetMixOutputChannels(2)),
        ));

    let seg_fmt_pills = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(pill_btn(
            "seg-fmt-wav",
            "wav",
            form.seg_format == SegmentAudioFormat::Wav,
            dispatch.on_click(AppAction::SetSpeakAudioFormat(SegmentAudioFormat::Wav)),
        ))
        .child(pill_btn(
            "seg-fmt-flac",
            "flac",
            form.seg_format == SegmentAudioFormat::Flac,
            dispatch.on_click(AppAction::SetSpeakAudioFormat(SegmentAudioFormat::Flac)),
        ))
        .child(pill_btn(
            "seg-fmt-mp3",
            "mp3",
            form.seg_format == SegmentAudioFormat::Mp3,
            dispatch.on_click(AppAction::SetSpeakAudioFormat(SegmentAudioFormat::Mp3)),
        ));

    let seg_q_pills = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(pill_btn(
            "seg-q-fast",
            "fast",
            form.seg_quality == MixOutputQuality::Fast,
            dispatch.on_click(AppAction::SetSpeakAudioQuality(MixOutputQuality::Fast)),
        ))
        .child(pill_btn(
            "seg-q-bal",
            "balanced",
            form.seg_quality == MixOutputQuality::Balanced,
            dispatch.on_click(AppAction::SetSpeakAudioQuality(MixOutputQuality::Balanced)),
        ))
        .child(pill_btn(
            "seg-q-best",
            "best",
            form.seg_quality == MixOutputQuality::Best,
            dispatch.on_click(AppAction::SetSpeakAudioQuality(MixOutputQuality::Best)),
        ));

    div()
        .pt(px(8.0))
        .border_t_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(section_title("CHAPTER OUTPUT (mix.output)"))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(out_fmt_pills)
                        .child(out_q_pills)
                        .child(ch_pills)
                        .child(workspace_field(
                            "ws-out-bitrate",
                            "Bitrate",
                            "48k",
                            &form.out_bitrate,
                            form.field == Some(WorkspaceField::OutBitrate),
                            dispatch.on_click(AppAction::FocusWsField(WorkspaceField::OutBitrate)),
                        ))
                        .child(workspace_field(
                            "ws-out-sr",
                            "Sample rate",
                            "48000",
                            &form.out_sample_rate,
                            form.field == Some(WorkspaceField::OutSampleRate),
                            dispatch.on_click(AppAction::FocusWsField(WorkspaceField::OutSampleRate)),
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(section_title("SEGMENT STORAGE (speak.audio)"))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(seg_fmt_pills)
                        .child(seg_q_pills)
                        .child(workspace_field(
                            "ws-seg-bitrate",
                            "MP3 bitrate",
                            "96k",
                            &form.seg_bitrate,
                            form.field == Some(WorkspaceField::SegBitrate),
                            dispatch.on_click(AppAction::FocusWsField(WorkspaceField::SegBitrate)),
                        )),
                ),
        )
}
