#![forbid(unsafe_code)]
//! Sans-I/O Unified Observability Dashboard & Signal Model (`v1.0.0`).
//!
//! Enforces the six non-negotiable architectural invariants in pure integer
//! fixed-point arithmetic (zero floating-point arithmetic, zero I/O).

pub mod annotations;
pub mod cardinality;
pub mod codec;
mod codec_enums;
pub mod dashboard;
pub mod dashboard_catalog;
pub mod dashboard_t1;
pub mod faults;
pub mod signals;
pub mod snapshot;
pub mod snapshot_demo;
mod snapshot_demo_t2;
pub mod watchdog;

pub use annotations::{ChangeAnnotation, ChangeAnnotationBus, ChangeCategory};
pub use cardinality::{
    ALLOWED_TSDB_LABELS, CardinalityGuard, ExemplarRoute, FORBIDDEN_TSDB_ATTRIBUTES,
    MAX_ACTIVE_PROMPT_VERSIONS, MAX_TENANT_ID_CARDINALITY,
};
pub use codec::{MAX_OBSERVABILITY_INPUT_BYTES, decode_and_validate_dashboard_spec_json};
pub use dashboard::{
    DashboardSpec, MAX_PANEL_TITLE_LEN, MAX_TIER0_PANELS, MAX_TIME_REFRESH_S, MIN_TIME_REFRESH_S,
    PanelSpec, validate_dashboard_spec,
};
pub use dashboard_catalog::canonical_tier0_dashboard;
pub use dashboard_t1::canonical_tier1_dashboards;
pub use faults::{
    FaultMatrixEntry, FaultMatrixReport, FaultTestOutcome, run_fault_injection_matrix,
};
pub use signals::{
    AiAlertEvaluation, CANONICAL_SIGNALS, LatencyHistogramQuantiles, SignalDescriptor,
    evaluate_ai_alerts, evaluate_platform_saturation, evaluate_saturation_heatmap,
    evaluate_slo_burn, lookup_signal,
};
pub use snapshot::{
    AiTrajectoryRow, HostGpuRow, ObservabilitySnapshot, PanelTelemetry, ReleaseDiffRecord,
    SERIES_GAP, SnapshotSource, TraceSpanRow,
};
pub use snapshot_demo::demo_observability_snapshot;
pub use watchdog::{
    WATCHDOG_HEARTBEAT_INTERVAL_S, WATCHDOG_PAGE_TIMEOUT_S, WatchdogEvaluator, WatchdogState,
    WatchdogStatus,
};

use serde::{Deserialize, Serialize};
use std::fmt;

/// Progressive disclosure tier (`0 = System Vital Signs`, `1 = Perspective`, `2 = Diagnostic`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Tier0 = 0,
    Tier1 = 1,
    Tier2 = 2,
}

impl Tier {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Tier0),
            1 => Some(Self::Tier1),
            2 => Some(Self::Tier2),
            _ => None,
        }
    }
}

/// Five canonical observability perspectives matching Tier 0 rows 1–5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Perspective {
    Reliability,
    AiMl,
    Platform,
    Infra,
    Observability,
}

impl Perspective {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reliability => "reliability",
            Self::AiMl => "ai-ml",
            Self::Platform => "platform",
            Self::Infra => "infra",
            Self::Observability => "o11y",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Reliability => "RELIABILITY",
            Self::AiMl => "AI/ML",
            Self::Platform => "PLATFORM",
            Self::Infra => "INFRASTRUCTURE",
            Self::Observability => "OBSERVABILITY",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "reliability" => Some(Self::Reliability),
            "ai-ml" | "ai_ml" | "ai" => Some(Self::AiMl),
            "platform" => Some(Self::Platform),
            "infra" | "infrastructure" => Some(Self::Infra),
            "o11y" | "observability" => Some(Self::Observability),
            _ => None,
        }
    }
}

/// Allowed aggregations in Dashboard-as-Code specs (`mean`/`avg` intentionally absent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aggregation {
    Min,
    Max,
    Sum,
    P50,
    P95,
    P99,
    Heatmap,
}

/// Semantic signal category governing aggregation invariants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    LatencyHistogram,
    Saturation,
    ErrorRate,
    Throughput,
    BurnRate,
    Gauge,
    Counter,
    PipelineHealth,
    Cost,
    Security,
}

/// Multi-window SLO and AI alert severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    Ok,
    Ticket,
    Page,
}

/// Structured domain & schema validation error with stable machine codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservabilityError {
    code: &'static str,
    message: String,
    is_schema_syntax: bool,
}

impl ObservabilityError {
    #[must_use]
    pub fn invariant(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            is_schema_syntax: false,
        }
    }

    #[must_use]
    pub fn syntax(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            is_schema_syntax: true,
        }
    }

    #[must_use]
    pub const fn code(&self) -> &'static str {
        self.code
    }

    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    #[must_use]
    pub const fn is_syntax(&self) -> bool {
        self.is_schema_syntax
    }
}

impl fmt::Display for ObservabilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for ObservabilityError {}
