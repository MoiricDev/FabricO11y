#![forbid(unsafe_code)]
//! The night theme of kennedy.mosoti.dev, converted from its OKLCH tokens to sRGB.
//!
//! There is one strong color. It marks what is selected and what needs attention.

use fabric_core::flight_deck::{Health, Tone};

/// 24-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// `--canvas`. The deck leaves the background to the terminal, and kmscon is
/// configured to use this color. Only the PNG export paints it.
pub const CANVAS: Rgb = Rgb(9, 11, 15);
/// `--raised`, behind a quiet chip.
pub const RAISED: Rgb = Rgb(30, 34, 41);
/// `--fill`, for rules and the empty part of a gauge.
pub const FILL: Rgb = Rgb(57, 61, 69);
/// `--ink`.
pub const INK: Rgb = Rgb(224, 222, 218);
/// `--ink-muted`.
pub const MUTED: Rgb = Rgb(149, 152, 160);
/// `--accent`.
pub const ACCENT: Rgb = Rgb(249, 204, 26);
/// `--on-accent`, for text on a filled chip.
pub const ON_ACCENT: Rgb = Rgb(25, 22, 11);
/// `--ok`.
pub const GOOD: Rgb = Rgb(135, 192, 161);
/// `--bad`.
pub const BAD: Rgb = Rgb(214, 133, 127);

#[must_use]
pub const fn tone_color(tone: Tone) -> Rgb {
    match tone {
        Tone::Normal => INK,
        Tone::Muted => MUTED,
        Tone::Good => GOOD,
        Tone::Warn => ACCENT,
        Tone::Bad => BAD,
    }
}

/// Foreground and optional chip fill of a status badge. Calm states get no fill,
/// so a filled chip always means something to look at.
#[must_use]
pub const fn badge_colors(health: Health) -> (Rgb, Option<Rgb>) {
    match health {
        Health::Ok => (GOOD, None),
        Health::Idle => (MUTED, None),
        Health::NoData => (INK, Some(RAISED)),
        Health::Warn => (ON_ACCENT, Some(ACCENT)),
        Health::Crit => (ON_ACCENT, Some(BAD)),
    }
}
