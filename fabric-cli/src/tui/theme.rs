#![forbid(unsafe_code)]
//! Tufte/Braun + `btop`/`k9s` high-contrast dark-slate truecolor palette.

use fabric_core::AlertSeverity;

/// 24-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub const BG_CANVAS: Rgb = Rgb(11, 15, 23); // #0B0F17
pub const BG_PANEL: Rgb = Rgb(17, 24, 39); // #111827
pub const BG_HEADER: Rgb = Rgb(15, 23, 42); // #0F172A

pub const BORDER_SUBTLE: Rgb = Rgb(42, 54, 76); // #2A364C
pub const BORDER_FOCUS: Rgb = Rgb(56, 189, 248); // #38BDF8

pub const INK_PRIMARY: Rgb = Rgb(236, 241, 248); // #ECF1F8
pub const INK_SECONDARY: Rgb = Rgb(186, 198, 214); // #BAC6D6
pub const INK_MUTED: Rgb = Rgb(128, 144, 168); // #8090A8

pub const ACCENT_OK: Rgb = Rgb(34, 197, 94); // #22C55E
pub const ACCENT_CYAN: Rgb = Rgb(56, 189, 248); // #38BDF8
pub const ACCENT_TICKET: Rgb = Rgb(245, 158, 11); // #F59E0B
pub const ACCENT_PAGE: Rgb = Rgb(239, 68, 68); // #EF4444
pub const ACCENT_MARKER: Rgb = Rgb(251, 191, 36); // #FBBF24
pub const ACCENT_AI: Rgb = Rgb(167, 139, 250); // #A78BFA

/// Maps alert severity to semantic foreground color.
#[must_use]
pub const fn severity_color(sev: AlertSeverity) -> Rgb {
    match sev {
        AlertSeverity::Ok => ACCENT_OK,
        AlertSeverity::Ticket => ACCENT_TICKET,
        AlertSeverity::Page => ACCENT_PAGE,
    }
}

/// 4-stop perceptual saturation heatmap color ramp (`0..=100`) matching legend `0-24 / 25-49 / 50-74 / 75-100%`.
#[must_use]
pub const fn heatmap_color(pct: u8) -> Rgb {
    match pct {
        0..=24 => Rgb(30, 58, 95),    // cool slate-blue
        25..=49 => Rgb(14, 116, 144), // deep cyan
        50..=74 => Rgb(22, 163, 74),  // emerald
        _ => Rgb(220, 38, 38),        // crimson high-saturation outlier
    }
}
