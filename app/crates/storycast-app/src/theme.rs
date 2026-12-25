//! Neutral obsidian design tokens matched to the Antigravity desktop chrome.

use gpui::{rgb, Rgba};

/// Deepest neutral obsidian surface (window background, sidebar).
pub fn bg_base() -> Rgba {
    rgb(0x0c0d10)
}

/// Primary elevated surface (cards, nodes, inspector drawer).
pub fn bg_surface() -> Rgba {
    rgb(0x131519)
}

/// Raised interactive surface (active rows, player bar, segmented pills).
pub fn bg_elevated() -> Rgba {
    rgb(0x1c1e23)
}

/// Subtle hover surface.
pub fn bg_hover() -> Rgba {
    rgb(0x23262d)
}

/// 1px hairline border.
pub fn border() -> Rgba {
    rgb(0x24262c)
}

/// Stronger outlined control border (matches `+ New Conversation` outline).
pub fn border_strong() -> Rgba {
    rgb(0x363942)
}

/// Crisp primary text.
pub fn text_primary() -> Rgba {
    rgb(0xedeff2)
}

/// Secondary readable text.
pub fn text_secondary() -> Rgba {
    rgb(0xc3c7cf)
}

/// Tertiary muted text (hints, timestamps, section headers).
pub fn text_muted() -> Rgba {
    rgb(0x737884)
}

/// Primary accent.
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
    rgb(0x666b75)
}
