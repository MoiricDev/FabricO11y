#![forbid(unsafe_code)]
//! Snapshot telemetry domain structs for the 3-Tier Unified Observability TUI.

use super::{
    AlertSeverity, ChangeAnnotation, ChangeCategory, LatencyHistogramQuantiles, Perspective,
};
use serde::{Deserialize, Serialize};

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
    pub heatmap_rows: Vec<Vec<u8>>,
    pub histogram: Option<LatencyHistogramQuantiles>,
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
    pub status_code: u16,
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
    pub gpu_util_pct: u8,
    pub vram_free_mib: u32,
    pub temp_c: u8,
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
