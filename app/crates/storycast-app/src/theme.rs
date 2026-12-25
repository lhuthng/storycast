//! Antigravity-inspired dark obsidian design tokens and layout constants.

use gpui::{rgb, Rgba};

/// Deepest app chrome surface (window background, sidebar).
pub fn bg_base() -> Rgba {
    rgb(0x0b0d12)
}

/// Primary elevated surface (cards, nodes, inspector drawer).
pub fn bg_surface() -> Rgba {
    rgb(0x11151d)
}

/// Raised interactive surface (buttons, inputs, active rows, player bar).
pub fn bg_elevated() -> Rgba {
    rgb(0x181e29)
}

/// Subtle hover surface.
#[allow(dead_code)]
pub fn bg_hover() -> Rgba {
    rgb(0x202736)
}

/// 1px hairline border.
pub fn border() -> Rgba {
    rgb(0x232a38)
}

/// Stronger focused/selected border.
pub fn border_strong() -> Rgba {
    rgb(0x3a4660)
}

/// Primary crisp text.
pub fn text_primary() -> Rgba {
    rgb(0xe8edf5)
}

/// Secondary muted text.
pub fn text_secondary() -> Rgba {
    rgb(0x98a4b8)
}

/// Tertiary subtle text (hints, timestamps).
pub fn text_muted() -> Rgba {
    rgb(0x647084)
}

/// Primary accent (indigo-blue).
pub fn accent() -> Rgba {
    rgb(0x6b9cff)
}

/// Active/running green.
pub fn status_ok() -> Rgba {
    rgb(0x3ddc97)
}

/// Warning/paused/stale amber.
pub fn status_warn() -> Rgba {
    rgb(0xf5b841)
}

/// Error/failed red.
pub fn status_err() -> Rgba {
    rgb(0xf06464)
}

/// Neutral offline/disabled slate.
pub fn status_idle() -> Rgba {
    rgb(0x5b6475)
}
