#![forbid(unsafe_code)]
//! Canonical 23 perspective signals + cross-cutting signals, histogram exemplar
//! bindings, multi-window SLO burn alerting, and fast-proxy vs. async-eval AI
//! semantic lag alerting (zero floats).

use super::{AlertSeverity, Perspective, SignalKind};
use serde::{Deserialize, Serialize};

/// Static descriptor for one canonical signal in the v1.0.0 specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalDescriptor {
    pub name: &'static str,
    pub perspective: Option<Perspective>,
    pub kind: SignalKind,
    pub unit: &'static str,
    pub requires_exemplar: bool,
}

/// All 23 perspective signals + 3 cross-cutting signals (`state.*`, `sec.*`, `finops.*`).
pub const CANONICAL_SIGNALS: &[SignalDescriptor] = &[
    // Row 1: Reliability (4)
    SignalDescriptor {
        name: "slo.burn_rate",
        perspective: Some(Perspective::Reliability),
        kind: SignalKind::BurnRate,
        unit: "milli_x",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "service.error_ratio",
        perspective: Some(Perspective::Reliability),
        kind: SignalKind::ErrorRate,
        unit: "bps",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "service.latency_p99_us",
        perspective: Some(Perspective::Reliability),
        kind: SignalKind::LatencyHistogram,
        unit: "us",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "service.request_rate_rps",
        perspective: Some(Perspective::Reliability),
        kind: SignalKind::Throughput,
        unit: "rps",
        requires_exemplar: false,
    },
    // Row 2: AI/ML (5)
    SignalDescriptor {
        name: "ai.ttft_p99_us",
        perspective: Some(Perspective::AiMl),
        kind: SignalKind::LatencyHistogram,
        unit: "us",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "ai.tpot_p99_us",
        perspective: Some(Perspective::AiMl),
        kind: SignalKind::LatencyHistogram,
        unit: "us",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "ai.tool_schema_error_bps",
        perspective: Some(Perspective::AiMl),
        kind: SignalKind::ErrorRate,
        unit: "bps",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "ai.semantic_eval_lag_s",
        perspective: Some(Perspective::AiMl),
        kind: SignalKind::Gauge,
        unit: "s",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "ai.token_throughput_tps",
        perspective: Some(Perspective::AiMl),
        kind: SignalKind::Throughput,
        unit: "tps",
        requires_exemplar: false,
    },
    // Row 3: Platform (4)
    SignalDescriptor {
        name: "platform.queue_depth_max",
        perspective: Some(Perspective::Platform),
        kind: SignalKind::Saturation,
        unit: "items",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "platform.quota_utilization_max_bps",
        perspective: Some(Perspective::Platform),
        kind: SignalKind::Saturation,
        unit: "bps",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "platform.scheduler_wait_p99_us",
        perspective: Some(Perspective::Platform),
        kind: SignalKind::LatencyHistogram,
        unit: "us",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "platform.consumer_lag_max",
        perspective: Some(Perspective::Platform),
        kind: SignalKind::Saturation,
        unit: "msgs",
        requires_exemplar: false,
    },
    // Row 4: Infrastructure (5)
    SignalDescriptor {
        name: "infra.cpu_psi_max_bps",
        perspective: Some(Perspective::Infra),
        kind: SignalKind::Saturation,
        unit: "bps",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "infra.mem_psi_max_bps",
        perspective: Some(Perspective::Infra),
        kind: SignalKind::Saturation,
        unit: "bps",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "infra.gpu_util_heatmap",
        perspective: Some(Perspective::Infra),
        kind: SignalKind::Saturation,
        unit: "bps",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "infra.io_saturation_max_bps",
        perspective: Some(Perspective::Infra),
        kind: SignalKind::Saturation,
        unit: "bps",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "infra.vram_free_min_mib",
        perspective: Some(Perspective::Infra),
        kind: SignalKind::Gauge,
        unit: "mib",
        requires_exemplar: false,
    },
    // Row 5: Observability (5)
    SignalDescriptor {
        name: "o11y.ingest_drop_bps",
        perspective: Some(Perspective::Observability),
        kind: SignalKind::PipelineHealth,
        unit: "bps",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "o11y.pipeline_lag_p99_us",
        perspective: Some(Perspective::Observability),
        kind: SignalKind::LatencyHistogram,
        unit: "us",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "o11y.watchdog_heartbeat_age_s",
        perspective: Some(Perspective::Observability),
        kind: SignalKind::PipelineHealth,
        unit: "s",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "o11y.cardinality_reject_count",
        perspective: Some(Perspective::Observability),
        kind: SignalKind::Counter,
        unit: "count",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "o11y.wal_backpressure_max_bps",
        perspective: Some(Perspective::Observability),
        kind: SignalKind::Saturation,
        unit: "bps",
        requires_exemplar: false,
    },
    // Cross-Cutting Signals (3)
    SignalDescriptor {
        name: "state.replication_lag_max_ms",
        perspective: None,
        kind: SignalKind::Saturation,
        unit: "ms",
        requires_exemplar: false,
    },
    SignalDescriptor {
        name: "sec.auth_failure_rate",
        perspective: None,
        kind: SignalKind::Security,
        unit: "rps",
        requires_exemplar: true,
    },
    SignalDescriptor {
        name: "finops.burn_nusd_per_hr",
        perspective: None,
        kind: SignalKind::Cost,
        unit: "nusd_hr",
        requires_exemplar: false,
    },
];

/// Looks up a canonical signal descriptor by name (`O(S)` where `S = 26`, `O(1)` space).
#[must_use]
pub fn lookup_signal(name: &str) -> Option<&'static SignalDescriptor> {
    CANONICAL_SIGNALS.iter().find(|s| s.name == name)
}

/// Histogram latency quantiles bound to an exemplar `trace_id` (Invariant 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatencyHistogramQuantiles {
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub exemplar_trace_id: String,
}

/// Evaluates multi-window SLO error-budget burn rate in milli-units (`14.4x = 14_400`, `3.0x = 3_000`).
///
/// - `1h > 14.4 && 5m > 14.4` => `AlertSeverity::Page`
/// - `24h > 3.0 && 2h > 3.0` => `AlertSeverity::Ticket`
/// - Otherwise `AlertSeverity::Ok`
///
/// Complexity: `O(1)` time and space.
#[must_use]
pub const fn evaluate_slo_burn(
    burn_1h_milli: u64,
    burn_5m_milli: u64,
    burn_24h_milli: u64,
    burn_2h_milli: u64,
) -> AlertSeverity {
    if burn_1h_milli > 14_400 && burn_5m_milli > 14_400 {
        AlertSeverity::Page
    } else if burn_24h_milli > 3_000 && burn_2h_milli > 3_000 {
        AlertSeverity::Ticket
    } else {
        AlertSeverity::Ok
    }
}

/// Outcome of fast AI proxy vs. async semantic evaluation alerting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiAlertEvaluation {
    pub fast_proxy_severity: AlertSeverity,
    pub async_eval_severity: AlertSeverity,
}

/// Evaluates fast AI proxies (`5m–15m` = `300..=900s` -> `Page`) vs. async semantic evals
/// (`1h–6h` = `3600..=21600s` -> `Ticket`) in pure integer basis points (`10_000 = 1.0x`).
///
/// Complexity: `O(1)` time and space.
#[must_use]
pub const fn evaluate_ai_alerts(
    fast_proxy_window_s: u32,
    fast_proxy_error_bps: u32,
    fast_proxy_latency_ratio_bps: u32,
    async_eval_window_s: u32,
    async_eval_drift_bps: u32,
) -> AiAlertEvaluation {
    let fast_in_window = fast_proxy_window_s >= 300 && fast_proxy_window_s <= 900;
    let fast_proxy_severity = if fast_in_window
        && (fast_proxy_error_bps >= 200 || fast_proxy_latency_ratio_bps >= 20_000)
    {
        AlertSeverity::Page
    } else {
        AlertSeverity::Ok
    };

    let async_in_window = async_eval_window_s >= 3_600 && async_eval_window_s <= 21_600;
    let async_eval_severity = if async_in_window && async_eval_drift_bps >= 500 {
        AlertSeverity::Ticket
    } else {
        AlertSeverity::Ok
    };

    AiAlertEvaluation {
        fast_proxy_severity,
        async_eval_severity,
    }
}

/// Evaluates worst-case Platform queue/quota saturation without fleet averaging (`O(1)`).
#[must_use]
pub const fn evaluate_platform_saturation(
    queue_depth_max: u64,
    queue_cap: u64,
    quota_util_max_bps: u32,
) -> AlertSeverity {
    let queue_high =
        queue_cap > 0 && queue_depth_max.saturating_mul(100) >= queue_cap.saturating_mul(75);
    if queue_high || quota_util_max_bps >= 9_000 {
        AlertSeverity::Page
    } else if quota_util_max_bps >= 8_000 {
        AlertSeverity::Ticket
    } else {
        AlertSeverity::Ok
    }
}

/// Evaluates 1-of-N node saturation matrix via worst-case `max` (never fleet average; `O(N*M)`).
#[must_use]
pub fn evaluate_saturation_heatmap(matrix: &[Vec<u8>]) -> (u8, u8, AlertSeverity) {
    let mut sum: u64 = 0;
    let mut count: u64 = 0;
    let mut worst: u8 = 0;
    for row in matrix {
        for &v in row {
            sum = sum.saturating_add(u64::from(v));
            count = count.saturating_add(1);
            if v > worst {
                worst = v;
            }
        }
    }
    let avg = sum.checked_div(count).unwrap_or(0) as u8;
    let sev = if worst >= 95 {
        AlertSeverity::Page
    } else if worst >= 85 {
        AlertSeverity::Ticket
    } else {
        AlertSeverity::Ok
    };
    (avg, worst, sev)
}
