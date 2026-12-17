#![forbid(unsafe_code)]
//! Strict JSON enum parsers for Dashboard-as-Code panels.

use super::{Aggregation, ObservabilityError, SignalKind};

pub(super) fn syn_err(code: &'static str, msg: impl Into<String>) -> ObservabilityError {
    ObservabilityError::syntax(code, msg)
}

pub(super) fn req<T>(val: Option<T>, field: &str) -> Result<T, ObservabilityError> {
    val.ok_or_else(|| syn_err("obs-missing-field", format!("missing `{field}`")))
}

pub(super) fn parse_aggregation(s: &str) -> Result<Aggregation, ObservabilityError> {
    match s {
        "mean" | "avg" | "average" => Err(ObservabilityError::invariant(
            "obs-mean-latency-forbidden",
            "Invariant 2 violation: mean/avg aggregation is forbidden in Tier 0 and Tier 1",
        )),
        "min" => Ok(Aggregation::Min),
        "max" => Ok(Aggregation::Max),
        "sum" => Ok(Aggregation::Sum),
        "p50" => Ok(Aggregation::P50),
        "p95" => Ok(Aggregation::P95),
        "p99" => Ok(Aggregation::P99),
        "heatmap" => Ok(Aggregation::Heatmap),
        _ => Err(syn_err(
            "obs-invalid-aggregation",
            format!("unknown aggregation `{s}`"),
        )),
    }
}

pub(super) fn parse_signal_kind(s: &str) -> Result<SignalKind, ObservabilityError> {
    match s {
        "latency_histogram" => Ok(SignalKind::LatencyHistogram),
        "saturation" => Ok(SignalKind::Saturation),
        "error_rate" => Ok(SignalKind::ErrorRate),
        "throughput" => Ok(SignalKind::Throughput),
        "burn_rate" => Ok(SignalKind::BurnRate),
        "gauge" => Ok(SignalKind::Gauge),
        "counter" => Ok(SignalKind::Counter),
        "pipeline_health" => Ok(SignalKind::PipelineHealth),
        "cost" => Ok(SignalKind::Cost),
        "security" => Ok(SignalKind::Security),
        _ => Err(syn_err(
            "obs-invalid-signal-kind",
            format!("unknown signal_kind `{s}`"),
        )),
    }
}
