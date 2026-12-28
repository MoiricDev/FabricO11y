#![forbid(unsafe_code)]
//! Snapshot telemetry domain structs for the 3-Tier Unified Observability TUI.

use super::{
    AlertSeverity, ChangeAnnotation, ChangeCategory, LatencyHistogramQuantiles, Perspective,
};
use serde::{Deserialize, Serialize};

/// Marks a [`PanelTelemetry::series`] interval in which nothing was measured.
pub const SERIES_GAP: u64 = u64::MAX;

/// Where a snapshot's values came from. Every renderer shows this label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotSource {
    /// Fixed illustrative values; nothing was measured.
    Demo,
    /// Answered by a running collector daemon.
    Daemon,
    /// Sampled from this host on demand because no daemon answered.
    Sampled,
    /// Host telemetry could not be read.
    Unavailable,
}

impl SnapshotSource {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Demo => "DEMO DATA",
            Self::Daemon => "LIVE",
            Self::Sampled => "SAMPLED, NO DAEMON",
            Self::Unavailable => "NO DATA",
        }
    }
}

/// Telemetry payload for one Tier 0 / Tier 1 panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelTelemetry {
    pub panel_id: String,
    pub title: String,
    pub perspective: Perspective,
    pub headline: String,
    pub subtitle: String,
    pub severity: AlertSeverity,
    pub series: Vec<u64>,
    /// The value that fills the chart, for a signal with a natural limit. Charts start at zero.
    #[serde(default)]
    pub scale_max: Option<u64>,
    pub heatmap_rows: Vec<Vec<u8>>,
    /// One label per heatmap row.
    #[serde(default)]
    pub heatmap_labels: Vec<String>,
    pub histogram: Option<LatencyHistogramQuantiles>,
    /// Short name under which the headline value also appears in the Tier 0 ribbon.
    #[serde(default)]
    pub kpi_label: Option<String>,
    /// No source supplied this signal; `subtitle` says why and `severity` carries no meaning.
    #[serde(default)]
    pub no_data: bool,
}

/// Tier 2 Trace Waterfall span row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceSpanRow {
    pub trace_id: String,
    pub span_id: String,
    pub depth: u8,
    pub service: String,
    pub operation: String,
    pub start_us: u64,
    pub duration_us: u64,
    pub status: String,
    pub is_error: bool,
}

/// Tier 2 AI Trajectory / Eval Viewer row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTrajectoryRow {
    pub session_id: String,
    pub model_id: String,
    pub prompt_version: String,
    pub ttft_us: u64,
    pub tpot_us: u64,
    pub tool_schema_ok: bool,
    pub eval_score_bps: u32,
    pub note: String,
}

/// Tier 2 Live Host/GPU + Journal/Kernel Stream row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostGpuRow {
    pub node_id: String,
    pub cpu_psi_bps: u32,
    pub mem_psi_bps: u32,
    pub gpu_util_pct: Option<u8>,
    pub vram_free_mib: Option<u32>,
    pub temp_c: Option<u8>,
    pub journal_line: String,
}

/// Tier 2 Release Diff record bound to a Change Annotation `artifact_ref`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseDiffRecord {
    pub artifact_ref: String,
    pub event_id: String,
    pub category: ChangeCategory,
    pub actor: String,
    pub summary: String,
    pub error_bps_before: u32,
    pub error_bps_after: u32,
    pub p99_us_before: u64,
    pub p99_us_after: u64,
}

/// Complete telemetry snapshot rendered across Tier 0, Tier 1, and Tier 2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservabilitySnapshot {
    pub source: SnapshotSource,
    pub window_from_s: i64,
    pub window_to_s: i64,
    pub now_utc: String,
    pub env: String,
    pub region: String,
    pub service: String,
    pub panels: Vec<PanelTelemetry>,
    pub annotations: Vec<ChangeAnnotation>,
    pub traces: Vec<TraceSpanRow>,
    pub ai_trajectories: Vec<AiTrajectoryRow>,
    pub hosts: Vec<HostGpuRow>,
    pub release_diffs: Vec<ReleaseDiffRecord>,
}
