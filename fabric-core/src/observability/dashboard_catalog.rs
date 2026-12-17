#![forbid(unsafe_code)]
//! Canonical Tier 0 (`5x3 = 15 panels`) Dashboard-as-Code specification.

use super::{Aggregation, DashboardSpec, PanelSpec, Perspective, SignalKind, Tier};

pub(super) type PanelTuple<'a> = (
    &'a str,
    &'a str,
    Perspective,
    &'a str,
    SignalKind,
    Aggregation,
    Option<&'a str>,
);

pub(super) fn build_panels(rows: &[PanelTuple<'_>]) -> Vec<PanelSpec> {
    rows.iter()
        .map(
            |&(id, title, perspective, signal, signal_kind, aggregation, ex)| PanelSpec {
                id: id.to_string(),
                title: title.to_string(),
                perspective,
                signal: signal.to_string(),
                signal_kind,
                aggregation,
                exemplar_field: ex.map(str::to_string),
            },
        )
        .collect()
}

/// Canonical Tier 0 (`System Vital Signs`, exact 5 rows x 3 panels = 15 panels).
#[must_use]
pub fn canonical_tier0_dashboard() -> DashboardSpec {
    use Aggregation as A;
    use Perspective as P;
    use SignalKind as K;
    let ex = Some("trace_id");
    DashboardSpec {
        id: "t0-system-vital-signs".to_string(),
        tier: Tier::Tier0,
        refresh_interval_s: 10,
        annotations_enabled: true,
        panels: build_panels(&[
            (
                "t0-r1-c1",
                "SLO Burn (1h/5m)",
                P::Reliability,
                "slo.burn_rate",
                K::BurnRate,
                A::Max,
                None,
            ),
            (
                "t0-r1-c2",
                "HTTP 5xx Error Ratio",
                P::Reliability,
                "service.error_ratio",
                K::ErrorRate,
                A::P99,
                ex,
            ),
            (
                "t0-r1-c3",
                "Service Latency p50/p95/p99",
                P::Reliability,
                "service.latency_p99_us",
                K::LatencyHistogram,
                A::P99,
                ex,
            ),
            (
                "t0-r2-c1",
                "AI TTFT/TPOT p99",
                P::AiMl,
                "ai.ttft_p99_us",
                K::LatencyHistogram,
                A::P99,
                ex,
            ),
            (
                "t0-r2-c2",
                "Tool Schema Err (5m Proxy)",
                P::AiMl,
                "ai.tool_schema_error_bps",
                K::ErrorRate,
                A::Max,
                ex,
            ),
            (
                "t0-r2-c3",
                "Semantic Eval Lag (6h Async)",
                P::AiMl,
                "ai.semantic_eval_lag_s",
                K::Gauge,
                A::Max,
                None,
            ),
            (
                "t0-r3-c1",
                "Queue Depth (Worst-Case)",
                P::Platform,
                "platform.queue_depth_max",
                K::Saturation,
                A::Max,
                None,
            ),
            (
                "t0-r3-c2",
                "Quota Utilization (Max)",
                P::Platform,
                "platform.quota_utilization_max_bps",
                K::Saturation,
                A::Max,
                None,
            ),
            (
                "t0-r3-c3",
                "Scheduler Wait p99",
                P::Platform,
                "platform.scheduler_wait_p99_us",
                K::LatencyHistogram,
                A::P99,
                ex,
            ),
            (
                "t0-r4-c1",
                "CPU / Mem PSI (Max)",
                P::Infra,
                "infra.cpu_psi_max_bps",
                K::Saturation,
                A::Max,
                None,
            ),
            (
                "t0-r4-c2",
                "GPU Util 2D Heatmap",
                P::Infra,
                "infra.gpu_util_heatmap",
                K::Saturation,
                A::Heatmap,
                None,
            ),
            (
                "t0-r4-c3",
                "VRAM Free Headroom (Min)",
                P::Infra,
                "infra.vram_free_min_mib",
                K::Gauge,
                A::Min,
                None,
            ),
            (
                "t0-r5-c1",
                "Ingest Drop Ratio",
                P::Observability,
                "o11y.ingest_drop_bps",
                K::PipelineHealth,
                A::Max,
                None,
            ),
            (
                "t0-r5-c2",
                "Pipeline Lag p99",
                P::Observability,
                "o11y.pipeline_lag_p99_us",
                K::LatencyHistogram,
                A::P99,
                ex,
            ),
            (
                "t0-r5-c3",
                "Watchdog Heartbeat (60s/180s)",
                P::Observability,
                "o11y.watchdog_heartbeat_age_s",
                K::PipelineHealth,
                A::Max,
                None,
            ),
        ]),
    }
}
