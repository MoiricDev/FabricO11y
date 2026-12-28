//! Renderer-neutral flight deck view.

use crate::edge_hud::EdgeHudProjection;
use serde::Serialize;

/// Condition of a section. Later variants outrank earlier ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Ok,
    Idle,
    NoData,
    Warn,
    Crit,
}

impl Health {
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Idle => "IDLE",
            Self::NoData => "NO DATA",
            Self::Warn => "WARN",
            Self::Crit => "CRIT",
        }
    }
}

/// What the GPU's memory says the appliance is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    Serving,
    IdleParked,
    /// VRAM is allocated, but nothing identifies the holder as Acumen.
    VramHeld,
    Unknown,
}

impl PowerState {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Serving => "SERVING",
            Self::IdleParked => "IDLE PARKED",
            Self::VramHeld => "VRAM HELD",
            Self::Unknown => "STATE UNKNOWN",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Normal,
    Muted,
    Good,
    Warn,
    Bad,
}

impl From<Health> for Tone {
    fn from(health: Health) -> Self {
        match health {
            Health::Ok => Self::Good,
            Health::Idle | Health::NoData => Self::Muted,
            Health::Warn => Self::Warn,
            Health::Crit => Self::Bad,
        }
    }
}

/// One labelled reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Field {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

impl Field {
    /// Shows a dash when the reading is absent.
    pub(super) fn new(label: &str, value: Option<String>) -> Self {
        match value {
            Some(value) => Self::toned(label, value, Tone::Normal),
            None => Self::toned(label, "—".into(), Tone::Muted),
        }
    }

    pub(super) fn toned(label: &str, value: String, tone: Tone) -> Self {
        Self {
            label: label.into(),
            value: crate::sanitize_terminal_text(&value),
            tone,
        }
    }
}

/// A horizontal bar with reserved zones at its free end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gauge {
    pub label: String,
    pub used: u64,
    pub total: u64,
    /// Free amount below which the reading is a warning.
    pub floor: u64,
    /// Free amount below which the reading is critical.
    pub reserve: u64,
    pub caption: String,
    pub health: Health,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trend {
    pub label: String,
    pub caption: String,
    pub series: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetailGroup {
    pub title: String,
    pub fields: Vec<Field>,
}

/// One of the five overview rows, with the detail behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Section {
    pub title: &'static str,
    pub health: Health,
    /// The most important thing to know, as a sentence.
    pub headline: String,
    /// Every other warning, for the detail view.
    pub notes: Vec<String>,
    pub gauge: Option<Gauge>,
    /// Most important first. A small screen shows a prefix and counts the rest.
    pub fields: Vec<Field>,
    pub trends: Vec<Trend>,
    pub detail: Vec<DetailGroup>,
}

/// The two lines that stay on screen in every view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TopStrip {
    pub host: String,
    pub state: PowerState,
    pub demo: bool,
    pub power: String,
    pub readings: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlightDeckView {
    pub top: TopStrip,
    pub sections: Vec<Section>,
    /// Canonical edge HUD projection, when every input it needs was read.
    pub projection: Option<EdgeHudProjection>,
}
