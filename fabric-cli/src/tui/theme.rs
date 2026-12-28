#![forbid(unsafe_code)]
//! The night palette of kennedy.mosoti.dev, converted from its OKLCH design tokens to sRGB.

use fabric_core::{AlertSeverity, PanelTelemetry};

/// 24-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `share` of the way from this color to `other`.
    #[must_use]
    pub fn mix(self, other: Self, share: f64) -> Self {
        let share = share.clamp(0.0, 1.0);
        let part =
            |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * share).round() as u8;
        Self(
            part(self.0, other.0),
            part(self.1, other.1),
            part(self.2, other.2),
        )
    }
}

// Neutrals cover most of the screen.
pub const BG_CANVAS: Rgb = Rgb(9, 11, 15); // --canvas
pub const BG_PANEL: Rgb = Rgb(19, 22, 28); // --surface
pub const BG_HERO: Rgb = Rgb(30, 34, 41); // --raised
pub const BG_HEADER: Rgb = BG_CANVAS;
pub const INK_PRIMARY: Rgb = Rgb(224, 222, 218); // --ink
pub const INK_SECONDARY: Rgb = INK_PRIMARY;
pub const INK_MUTED: Rgb = Rgb(149, 152, 160); // --ink-muted
pub const INK_DARK: Rgb = Rgb(25, 22, 11); // --on-accent
pub const LINE: Rgb = Rgb(107, 111, 119); // --line
pub const FILL: Rgb = Rgb(57, 61, 69); // --fill
pub const BORDER_SUBTLE: Rgb = FILL;
pub const BORDER_FOCUS: Rgb = INK_MUTED;

/// The one strong color: whatever is active or needs a look.
pub const ACCENT: Rgb = Rgb(249, 204, 26); // --accent

// Quiet status colors.
pub const ACCENT_OK: Rgb = Rgb(135, 192, 161); // --ok
pub const ACCENT_TICKET: Rgb = ACCENT;
pub const ACCENT_PAGE: Rgb = Rgb(214, 133, 127); // --bad
pub const ACCENT_MARKER: Rgb = LINE;
/// The planet, between the sky and the panel that floats over it.
pub const GROUND: Rgb = Rgb(14, 16, 21);
pub const WATER: Rgb = Rgb(124, 168, 200);
pub const DUCK: Rgb = Rgb(215, 195, 136); // --duck

/// Maps alert severity to semantic foreground color.
#[must_use]
pub const fn severity_color(sev: AlertSeverity) -> Rgb {
    match sev {
        AlertSeverity::Ok => ACCENT_OK,
        AlertSeverity::Ticket => ACCENT_TICKET,
        AlertSeverity::Page => ACCENT_PAGE,
    }
}

/// Severity color for a panel, or a neutral tone when nothing was measured.
#[must_use]
pub fn panel_color(panel: &PanelTelemetry) -> Rgb {
    if panel.no_data {
        INK_MUTED
    } else {
        severity_color(panel.severity)
    }
}

/// Maps alert severity to sparkline color.
#[must_use]
pub const fn sparkline_color(sev: AlertSeverity) -> Rgb {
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
        0..=24 => FILL,
        25..=49 => Rgb(96, 126, 115),
        50..=74 => ACCENT_OK,
        _ => ACCENT,
    }
}
