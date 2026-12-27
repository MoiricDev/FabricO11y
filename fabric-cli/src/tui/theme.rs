#![forbid(unsafe_code)]
//! Tufte/Braun + `btop`/`k9s` high-contrast dark-slate truecolor palette.

use fabric_core::{AlertSeverity, PanelTelemetry};

/// 24-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub const BG_CANVAS: Rgb = Rgb(10, 14, 22); // #0A0E16
pub const BG_PANEL: Rgb = Rgb(16, 23, 36); // #101724
pub const BG_HERO: Rgb = Rgb(24, 35, 56); // #182338 subtle elevated KPI strip
pub const BG_HEADER: Rgb = Rgb(13, 20, 34); // #0D1422

pub const BORDER_SUBTLE: Rgb = Rgb(42, 54, 76); // #2A364C
pub const BORDER_FOCUS: Rgb = Rgb(56, 189, 248); // #38BDF8

pub const INK_PRIMARY: Rgb = Rgb(242, 246, 252); // #F2F6FC
pub const INK_SECONDARY: Rgb = Rgb(186, 198, 214); // #BAC6D6
pub const INK_MUTED: Rgb = Rgb(152, 170, 196); // #98AAC4
pub const INK_DARK: Rgb = Rgb(10, 14, 22); // dark text on status pills

pub const ACCENT_OK: Rgb = Rgb(34, 197, 94); // #22C55E
pub const ACCENT_SPARK_MUTED: Rgb = Rgb(58, 130, 168); // #3A82A8 calm slate-teal sparklines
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

/// Severity color for a panel, or a neutral tone when nothing was measured.
#[must_use]
pub fn panel_color(panel: &PanelTelemetry) -> Rgb {
    if panel.no_data {
        INK_MUTED
    } else {
        severity_color(panel.severity)
    }
}

/// Maps alert severity to calm sparkline color (muted slate-teal for OK, status-tinted on WARN/CRIT).
#[must_use]
pub const fn sparkline_color(sev: AlertSeverity) -> Rgb {
    match sev {
        AlertSeverity::Ok => ACCENT_SPARK_MUTED,
        AlertSeverity::Ticket => ACCENT_TICKET,
        AlertSeverity::Page => ACCENT_PAGE,
    }
}

/// 4-stop perceptual saturation heatmap color ramp (`0..=100`) matching legend `0-24 / 25-49 / 50-74 / 75-100%`.
#[must_use]
pub const fn heatmap_color(pct: u8) -> Rgb {
    match pct {
        0..=24 => Rgb(28, 52, 86),    // deep slate-blue
        25..=49 => Rgb(18, 108, 136), // muted cyan-teal
        50..=74 => Rgb(202, 138, 4),  // warm amber
        _ => Rgb(220, 38, 38),        // crimson high-saturation outlier
    }
}
