//! Settings view: tabs for General, Providers, Workspace Models, and LLM Stats.

mod forms;
mod general;
mod models;
mod providers;
mod stats;

pub use forms::*;

use crate::app_config::AppConfig;
use crate::client::{ProviderInfo, ProviderTestResult};
use crate::dispatch::Dispatch;
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, FocusHandle, KeyDownEvent, Window};
use serde_json::Value;

/// Editable field of workspace settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceField {
    First,
    Last,
    MaxAhead,
    OutBitrate,
    OutSampleRate,
    SegBitrate,
}

/// Inline buffers for workspace range, crawl-ahead, and audio quality settings.
#[derive(Debug, Clone)]
pub struct WorkspaceSettingsForm {
    pub first: String,
    pub last: String,
    pub max_ahead: String,
    pub out_format: bm_protocol::MixOutputFormat,
    pub out_quality: bm_protocol::MixOutputQuality,
    pub out_bitrate: String,
    pub out_sample_rate: String,
    pub out_channels: u8,
    pub seg_format: bm_protocol::SegmentAudioFormat,
    pub seg_quality: bm_protocol::MixOutputQuality,
    pub seg_bitrate: String,
    pub field: Option<WorkspaceField>,
    pub dirty: bool,
}

impl Default for WorkspaceSettingsForm {
    fn default() -> Self {
        Self {
            first: String::new(),
            last: String::new(),
            max_ahead: String::new(),
            out_format: bm_protocol::MixOutputFormat::Mp3,
            out_quality: bm_protocol::MixOutputQuality::Balanced,
            out_bitrate: "48k".to_owned(),
            out_sample_rate: "48000".to_owned(),
            out_channels: 1,
            seg_format: bm_protocol::SegmentAudioFormat::Wav,
            seg_quality: bm_protocol::MixOutputQuality::Balanced,
            seg_bitrate: "96k".to_owned(),
            field: None,
            dirty: false,
        }
    }
}

impl WorkspaceSettingsForm {
    pub fn active_mut(&mut self) -> Option<&mut String> {
        match self.field? {
            WorkspaceField::First => Some(&mut self.first),
            WorkspaceField::Last => Some(&mut self.last),
            WorkspaceField::MaxAhead => Some(&mut self.max_ahead),
            WorkspaceField::OutBitrate => Some(&mut self.out_bitrate),
            WorkspaceField::OutSampleRate => Some(&mut self.out_sample_rate),
            WorkspaceField::SegBitrate => Some(&mut self.seg_bitrate),
        }
    }

    pub fn next_field(&mut self) {
        self.field = Some(match self.field {
            Some(WorkspaceField::First) => WorkspaceField::Last,
            Some(WorkspaceField::Last) => WorkspaceField::MaxAhead,
            Some(WorkspaceField::MaxAhead) => WorkspaceField::OutBitrate,
            Some(WorkspaceField::OutBitrate) => WorkspaceField::OutSampleRate,
            Some(WorkspaceField::OutSampleRate) => WorkspaceField::SegBitrate,
            _ => WorkspaceField::First,
        });
    }

    pub fn sync(&mut self, settings: &Value) {
        let text = |path: &str| {
            let pointer = format!("/{}", path.replace('.', "/"));
            match settings.pointer(&pointer) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(value)) => value.clone(),
                Some(other) => other.to_string(),
            }
        };
        self.first = text("range.first");
        self.last = text("range.last");
        self.max_ahead = text("crawl.max_ahead");
        let out = bm_protocol::MixOutputConfig::from_settings_value(settings.pointer("/mix/output"))
            .unwrap_or_default();
        self.out_format = out.format;
        self.out_quality = out.quality;
        self.out_bitrate = out.bitrate;
        self.out_sample_rate = out.sample_rate.to_string();
        self.out_channels = out.channels;
        let seg =
            bm_protocol::SegmentAudioConfig::from_settings_value(settings.pointer("/speak/audio"))
                .unwrap_or_default();
        self.seg_format = seg.format;
        self.seg_quality = seg.quality;
        self.seg_bitrate = seg.bitrate;
        self.dirty = false;
    }
}

pub struct SettingsProps<'a> {
    pub cfg: &'a AppConfig,
    pub ws_form: &'a WorkspaceSettingsForm,
    pub tab: SettingsTab,
    pub providers: &'a [ProviderInfo],
    pub providers_loaded: bool,
    pub providers_loading: bool,
    pub provider_form: Option<&'a ProviderForm>,
    pub provider_models: Option<&'a ProviderModelsPanel>,
    pub provider_test: Option<&'a (String, ProviderTestResult)>,
    pub provider_delete_error: Option<&'a (String, String)>,
    pub settings_input: Option<SettingsInput>,
    pub models_form: &'a ModelsForm,
    pub model_picker: Option<&'a ModelPickerState>,
    pub stats: Option<&'a Value>,
    pub stats_loading: bool,
    pub stats_filters: &'a StatsFilters,
    pub has_workspace: bool,
    pub ws_online: bool,
    pub cached_bm_path: Option<&'a std::path::Path>,
    pub cached_preview_bytes: u64,
    pub focus: &'a FocusHandle,
    pub dispatch: Dispatch,
}

pub fn render_settings(
    props: SettingsProps<'_>,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let mut tabs = div().flex().items_center().gap(px(6.0));
    for tab in SettingsTab::all() {
        let active = props.tab == tab;
        tabs = tabs.child(
            div()
                .id(gpui::SharedString::from(format!("settings-tab-{}", tab.label())))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(if active {
                    theme::accent()
                } else {
                    theme::bg_elevated()
                })
                .text_size(px(12.0))
                .font_weight(if active {
                    gpui::FontWeight::MEDIUM
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(if active {
                    theme::bg_base()
                } else {
                    theme::text_secondary()
                })
                .cursor_pointer()
                .on_click(props.dispatch.on_click(crate::dispatch::AppAction::SetSettingsTab(tab)))
                .child(tab.label()),
        );
    }

    let content = match props.tab {
        SettingsTab::General => general::render(&props),
        SettingsTab::Providers => providers::render(&props),
        SettingsTab::Models => models::render(&props),
        SettingsTab::Stats => stats::render(&props),
    };

    div()
        .id("settings-scroll")
        .flex_1()
        .min_h_0()
        .h_full()
        .overflow_y_scroll()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .track_focus(props.focus)
        .on_key_down(on_key)
        .child(
            div()
                .text_size(px(16.0))
                .text_color(theme::text_primary())
                .child("Settings"),
        )
        .child(tabs)
        .child(content)
        .into_any_element()
}
