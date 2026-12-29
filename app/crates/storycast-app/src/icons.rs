//! Embedded cute rounded-stroke SVG icons served via GPUI `AssetSource`.

use crate::theme;
use gpui::{svg, AssetSource, Result, Rgba, SharedString, Styled, Svg};
use std::borrow::Cow;

/// In-memory SVG icon asset source (zero disk files required).
pub struct StorycastAssets;

impl AssetSource for StorycastAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes = lookup_svg(path).map(|s| Cow::Borrowed(s.as_bytes()));
        Ok(bytes)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// Renders an embedded icon at `size` px with a visible default tint.
/// GPUI 0.2 requires `text_color` directly on `Svg`; without it nothing paints.
pub fn icon(name: &'static str, size: f32) -> Svg {
    icon_colored(name, size, theme::text_secondary())
}

/// Renders an embedded icon tinted to `color`.
pub fn icon_colored(name: &'static str, size: f32, color: Rgba) -> Svg {
    svg()
        .path(name)
        .size(gpui::px(size))
        .text_color(color)
        .flex_shrink_0()
}

fn lookup_svg(name: &str) -> Option<&'static str> {
    Some(match name {
        "panel-left" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="4"/><path d="M9 3v18"/></svg>"#
        }
        "panel-right" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="4"/><path d="M15 3v18"/></svg>"#
        }
        "network" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="15.5" y="15.5" width="5.5" height="5.5" rx="2"/><rect x="3" y="15.5" width="5.5" height="5.5" rx="2"/><rect x="9.25" y="3" width="5.5" height="5.5" rx="2"/><path d="M5.75 15.5v-2a2 2 0 0 1 2-2h8.5a2 2 0 0 1 2 2v2"/><path d="M12 11.5v-3"/></svg>"#
        }
        "activity" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12h-3l-2.5 7-5-14-2.5 7H3"/></svg>"#
        }
        "users" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M16 20v-1.5a4 4 0 0 0-4-4H7a4 4 0 0 0-4 4V20"/><circle cx="9.5" cy="7.5" r="3.5"/><path d="M21 20v-1.5a3.5 3.5 0 0 0-2.5-3.3"/><path d="M15.5 4.2a3.5 3.5 0 0 1 0 6.6"/></svg>"#
        }
        "code" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 17 21 12 16 7"/><polyline points="8 7 3 12 8 17"/></svg>"#
        }
        "package" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M11 21.5a2 2 0 0 0 2 0l6.8-3.8a2 2 0 0 0 1-1.7V8a2 2 0 0 0-1-1.7L13 2.5a2 2 0 0 0-2 0L4.2 6.3a2 2 0 0 0-1 1.7v8a2 2 0 0 0 1 1.7z"/><path d="M12 22V12"/><polyline points="3.6 7.2 12 12 20.4 7.2"/></svg>"#
        }
        "settings" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3.2"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>"#
        }
        "folder-open" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M4 19a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h4.2a2 2 0 0 1 1.6.8l1.1 1.4a2 2 0 0 0 1.6.8H19a2 2 0 0 1 2 2v1.5"/><path d="M4.2 19h14.4a2 2 0 0 0 1.9-1.5l1.3-5A1.8 1.8 0 0 0 20 10.3H8.2a2 2 0 0 0-1.9 1.4L4.2 19z"/></svg>"#
        }
        "refresh" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M20.5 12a8.5 8.5 0 0 0-14.8-5.7L3.5 8.5"/><path d="M3.5 3.5v5h5"/><path d="M3.5 12a8.5 8.5 0 0 0 14.8 5.7l2.2-2.2"/><path d="M15.5 15.5h5v5"/></svg>"#
        }
        "rotate-ccw" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9a8.5 8.5 0 1 1 2 7.2"/><path d="M4 4v5h5"/></svg>"#
        }
        "search" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7.5"/><path d="m20.5 20.5-4-4"/></svg>"#
        }
        "play" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="1.6" stroke-linejoin="round"><polygon points="7 5 19 12 7 19 7 5"/></svg>"#
        }
        "pause" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="none"><rect x="6" y="4.5" width="4.2" height="15" rx="2"/><rect x="13.8" y="4.5" width="4.2" height="15" rx="2"/></svg>"#
        }
        "stop" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="none"><rect x="6" y="6" width="12" height="12" rx="3"/></svg>"#
        }
        "note-eighth" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="4.2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l10-2v4" fill="none"/><circle cx="7" cy="18" r="2.8"/></svg>"#
        }
        "note-eighth-fill" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l10-2v4" fill="none"/><circle cx="7" cy="18" r="2.4"/></svg>"#
        }
        "note-quarter" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="4.2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 18V4" fill="none"/><ellipse cx="10" cy="18" rx="3.2" ry="2.4"/></svg>"#
        }
        "note-quarter-fill" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M13 18V4" fill="none"/><ellipse cx="10" cy="18" rx="2.8" ry="2"/></svg>"#
        }
        "note-beamed" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="4.2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 18V6l11-2v12" fill="none"/><circle cx="6" cy="18" r="2.6"/><circle cx="17" cy="16" r="2.6"/></svg>"#
        }
        "note-beamed-fill" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M8 18V6l11-2v12" fill="none"/><circle cx="6" cy="18" r="2.2"/><circle cx="17" cy="16" r="2.2"/></svg>"#
        }
        "note-whole" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="4.4" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="12" rx="6" ry="4"/></svg>"#
        }
        "note-whole-fill" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="12" rx="5.5" ry="3.5"/></svg>"#
        }
        "note-rest" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="4.4" stroke-linecap="round" stroke-linejoin="round"><path d="M10 4l4 4-4 4 4 4c-2 0-4 1-4 3s2 2 4 2"/></svg>"#
        }
        "note-rest-fill" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M10 4l4 4-4 4 4 4c-2 0-4 1-4 3s2 2 4 2"/></svg>"#
        }
        "skip-back" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><polygon points="18.5 19 9.5 12 18.5 5 18.5 19"/><line x1="5.5" x2="5.5" y1="18.5" y2="5.5"/></svg>"#
        }
        "skip-forward" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><polygon points="5.5 5 14.5 12 5.5 19 5.5 5"/><line x1="18.5" x2="18.5" y1="5.5" y2="18.5"/></svg>"#
        }
        "volume-2" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 6L6.5 9.5H4a1.5 1.5 0 0 0-1.5 1.5v2A1.5 1.5 0 0 0 4 14.5h2.5L11 18V6z"/><path d="M15.5 9.2a4.2 4.2 0 0 1 0 5.6"/><path d="M18.5 6.8a7.8 7.8 0 0 1 0 10.4"/></svg>"#
        }
        "more-horizontal" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="black" stroke="none"><circle cx="6" cy="12" r="2"/><circle cx="12" cy="12" r="2"/><circle cx="18" cy="12" r="2"/></svg>"#
        }
        "sparkles" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8L12 3z"/><path d="M18.5 16l.8 2 2 .8-2 .8-.8 2-.8-2-2-.8 2-.8.8-2z"/></svg>"#
        }
        "layers" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 8 12 13 3 8 12 3"/><path d="M3 12.5l9 5 9-5"/><path d="M3 17l9 5 9-5"/></svg>"#
        }
        "file-text" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="3" width="16" height="18" rx="3.5"/><path d="M8.5 8.5h7"/><path d="M8.5 12.5h7"/><path d="M8.5 16.5h4.5"/></svg>"#
        }
        "alert-triangle" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.4 4.3a1.9 1.9 0 0 1 3.2 0l7.3 12.6A1.9 1.9 0 0 1 19.3 20H4.7a1.9 1.9 0 0 1-1.6-3.1l7.3-12.6z"/><path d="M12 9.5v4"/><circle cx="12" cy="16.6" r="0.9" fill="black" stroke="none"/></svg>"#
        }
        "server" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="6.5" rx="2.5"/><rect x="3" y="13.5" width="18" height="6.5" rx="2.5"/><circle cx="7.5" cy="7.25" r="1" fill="black" stroke="none"/><circle cx="7.5" cy="16.75" r="1" fill="black" stroke="none"/></svg>"#
        }
        "laptop" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="5" width="16" height="11" rx="2.5"/><path d="M2.5 19h19"/></svg>"#
        }
        "check" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="5 12.5 10 17.5 19.5 7"/></svg>"#
        }
        "x" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg>"#
        }
        "chevron-down" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#
        }
        "chevron-up" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"><path d="m18 15-6-6-6 6"/></svg>"#
        }
        "chevron-right" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"#
        }
        "power" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v9"/><path d="M18.2 6.8a8.5 8.5 0 1 1-12.4 0"/></svg>"#
        }
        "unplug" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="m19 5 2.5-2.5"/><path d="m2.5 21.5 2.5-2.5"/><path d="M6.3 20.3a2.4 2.4 0 0 0 3.4 0L12 18l-6-6-2.3 2.3a2.4 2.4 0 0 0 0 3.4Z"/><path d="M7.5 13.5 10 11"/><path d="M10.5 16.5 13 14"/><path d="m12 6 6 6 2.3-2.3a2.4 2.4 0 0 0 0-3.4l-2.6-2.6a2.4 2.4 0 0 0-3.4 0Z"/></svg>"#
        }
        "scroll-text" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="3.5" width="16" height="17" rx="3.5"/><path d="M8.5 9h7"/><path d="M8.5 13h7"/><path d="M8.5 17h4"/></svg>"#
        }
        "cpu" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="5" y="5" rx="3.5"/><rect width="5" height="5" x="9.5" y="9.5" rx="1.2"/><path d="M9.5 2.5v2.5"/><path d="M14.5 2.5v2.5"/><path d="M9.5 19v2.5"/><path d="M14.5 19v2.5"/><path d="M2.5 9.5H5"/><path d="M2.5 14.5H5"/><path d="M19 9.5h2.5"/><path d="M19 14.5h2.5"/></svg>"#
        }
        "external-link" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3.5h5.5V9"/><path d="M10.5 13.5 20.5 3.5"/><path d="M18 13.5v4.5a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 18V8.5A2.5 2.5 0 0 1 6 6h4.5"/></svg>"#
        }
        "trash" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M4 6.5h16"/><path d="M18.5 6.5v12a2.5 2.5 0 0 1-2.5 2.5H8a2.5 2.5 0 0 1-2.5-2.5v-12"/><path d="M9 6.5v-1a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v1"/></svg>"#
        }
        // Cute chunky rounded-stroke Fleet & Orchestra icons
        "conductor" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M5 19l3.2-3.2" stroke-width="3.6"/><path d="M8.5 15.5L18.5 5.5"/><path d="M5 9.5c1.5-3.2 4.8-5 8.5-4.5"/><circle cx="19.5" cy="13.5" r="1.3" fill="black" stroke="none"/><path d="M14 19c2.5-.6 4.4-2.2 5.2-4.2"/></svg>"#
        }
        "instrument" | "inst-violin" => {
            // Cute chubby rounded violin silhouette
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4.5v5"/><path d="M10.5 4.5h3"/><path d="M9.2 9.5c-2.1 0-3.2 1.5-2.5 3.1.4.9.1 1.7-.7 2.4-1.3 1.2-1 3.6.8 4.6 1.5.8 3.4.9 5.2.9s3.7-.1 5.2-.9c1.8-1 2.1-3.4.8-4.6-.8-.7-1.1-1.5-.7-2.4.7-1.6-.4-3.1-2.5-3.1h-5.6z"/><path d="M10.5 14.5h3"/></svg>"#
        }
        "inst-trumpet" => {
            // Cute rounded brass horn with 2 tiny valve dots
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 12h10l6-4.5v9l-6-4.5"/><path d="M3.5 9.5v5"/><path d="M7.5 12v2.5a2.5 2.5 0 0 0 2.5 2.5h2a2.5 2.5 0 0 0 2.5-2.5V12"/><path d="M9.5 8.8v3.2"/><path d="M12.5 8.8v3.2"/></svg>"#
        }
        "inst-piano" => {
            // Cute rounded chunky piano keys card
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="5" width="17" height="14" rx="4"/><path d="M8.5 5v7.5" stroke-width="2.8"/><path d="M15.5 5v7.5" stroke-width="2.8"/><path d="M12 13v6"/></svg>"#
        }
        "inst-drum" => {
            // Cute chunky rounded drum with crossed sticks
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="11" rx="7.5" ry="3"/><path d="M4.5 11v5.2c0 1.8 3.4 3.3 7.5 3.3s7.5-1.5 7.5-3.3V11"/><path d="M7.5 4.2l5 4.3"/><path d="M16.5 4.2l-5 4.3"/></svg>"#
        }
        "inst-guitar" => {
            // Cute rounded ukulele/guitar with soundhole dot
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M15.5 8.5L20 4"/><path d="M18.2 3.5l2.3 2.3"/><path d="M14.5 9.5c-1.8-1.1-4.1-.8-5.5.6-.6.6-1 1.4-1.2 2.2-.8.3-1.6.7-2.2 1.4-1.6 1.6-1.6 4.1 0 5.6 1.6 1.6 4.1 1.6 5.6 0 .6-.6 1.1-1.4 1.4-2.2.8-.2 1.6-.6 2.2-1.2 1.4-1.4 1.7-3.7.6-5.5z"/><circle cx="10" cy="14" r="1.4" fill="black" stroke="none"/></svg>"#
        }
        "plus" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 12h13"/><path d="M12 5.5v13"/></svg>"#
        }
        "zed" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"><path d="M5 6h14L5 18h14"/></svg>"#
        }
        "vscode" => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="m17 3 4 2v14l-4 2-10-8-4 3-1-1 3-3-3-3 1-1 4 3 10-8z"/><path d="M17 3v18"/></svg>"#
        }
        _ => return None,
    })
}
