//! Bounded DataFusion-backed sovereign lineage, changepoint, and bivariate attribution query.

use crate::unified::{QueryDomain, UnifiedQuerySpec, execute_unified_query};
use fabric_core::{
    AttributionFinding, AttributionPair, FastDDSketch, HostSnapshot, MetricPoint, NamedRegimeShift,
    PageHinkleyCusum, StreamingBivariateAttribution,
};
use fabric_graph::{
    SovereignLineageReport, SovereignObservation, build_sovereign_lineage, parse_json_attributes,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// Query specification for `execute_sovereign_lineage_query`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SovereignQuerySpec {
    pub correlation_id: Option<String>,
    pub since_ms: Option<i64>,
    pub limit: usize,
}

/// Joined sovereign lineage, regime-shift, attribution, and tail-latency report.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SovereignAnalysisReport {
    pub domain: String,
    pub lineage: SovereignLineageReport,
    pub regime_shifts: Vec<NamedRegimeShift>,
    pub attributions: Vec<AttributionFinding>,
    pub latency_p50_ms: Option<f64>,
    pub latency_p95_ms: Option<f64>,
    pub latency_p99_ms: Option<f64>,
    pub latency_samples: u64,
}

/// Executes bounded `logs`, `traces`, and `metrics` queries and joins sovereign lineage in `O(E log E)`.
pub async fn execute_sovereign_lineage_query(
    data_dir: &Path,
    spec: &SovereignQuerySpec,
    live_metrics: &[MetricPoint],
    host_snapshot: Option<&HostSnapshot>,
) -> Result<SovereignAnalysisReport, String> {
    let limit = if spec.limit == 0 {
        500
    } else {
        spec.limit.clamp(1, 2000)
    };
    let mut where_clauses = Vec::new();
    if let Some(cid) = &spec.correlation_id {
        let trimmed = cid.trim();
        if !trimmed.is_empty() {
            where_clauses.push(format!("correlation_id={trimmed}"));
        }
    }

    let logs_spec = UnifiedQuerySpec {
        domain: QueryDomain::Logs,
        since_ms: spec.since_ms,
        where_clauses: where_clauses.clone(),
        group_by: Vec::new(),
        agg_specs: Vec::new(),
        limit,
    };
    let traces_spec = UnifiedQuerySpec {
        domain: QueryDomain::Traces,
        since_ms: spec.since_ms,
        where_clauses: where_clauses.clone(),
        group_by: Vec::new(),
        agg_specs: Vec::new(),
        limit,
    };
    let metrics_spec = UnifiedQuerySpec {
        domain: QueryDomain::Metrics,
        since_ms: spec.since_ms,
        where_clauses,
        group_by: Vec::new(),
        agg_specs: Vec::new(),
        limit,
    };

    let logs_res = execute_unified_query(data_dir, &logs_spec, &[], None).await?;
    let traces_res = execute_unified_query(data_dir, &traces_spec, &[], None).await?;
    let metrics_res =
        execute_unified_query(data_dir, &metrics_spec, live_metrics, host_snapshot).await?;

    let mut observations =
        Vec::with_capacity(logs_res.rows.len() + traces_res.rows.len() + metrics_res.rows.len());
    for row in &logs_res.rows {
        observations.push(row_to_observation("logs", row));
    }
    for row in &traces_res.rows {
        observations.push(row_to_observation("traces", row));
    }
    for row in &metrics_res.rows {
        observations.push(row_to_observation("metrics", row));
    }
    observations.sort_by_key(|o| o.timestamp_ms);

    let lineage = build_sovereign_lineage(&observations, host_snapshot);

    let mut sketch = FastDDSketch::<512>::default();
    let mut ph_latency = PageHinkleyCusum::new(1.0, 20.0, 5);
    let mut ph_t2 = PageHinkleyCusum::new(0.25, 4.0, 5);
    let mut ph_clock = PageHinkleyCusum::new(10.0, 100.0, 5);
    let mut ph_nll = PageHinkleyCusum::new(500.0, 5_000.0, 5);
    let mut ph_entropy = PageHinkleyCusum::new(10_000.0, 100_000.0, 5);
    let mut regime_shifts = Vec::new();
    let mut attribution = StreamingBivariateAttribution::new();
    let snap_psi = host_snapshot.map(|s| s.psi.memory_some.avg10);

    for obs in &observations {
        let lat = extract_f64(obs, "execution.duration_ms");
        if let Some(l) = lat {
            sketch.insert(l);
            if let Some(f) = ph_latency.observe(l) {
                regime_shifts.push(NamedRegimeShift {
                    metric: "step_latency_ms".into(),
                    finding: f,
                });
            }
            if let Some(psi) = extract_f64(obs, "psi_mem_some").or(snap_psi) {
                attribution.observe(AttributionPair::LatencyVsPsiMemSome, l, psi);
            }
        }
        if let Some(t2) = extract_f64(obs, "acumen.t2_hits") {
            if let Some(f) = ph_t2.observe(t2) {
                regime_shifts.push(NamedRegimeShift {
                    metric: "acumen.t2_hits".into(),
                    finding: f,
                });
            }
            if let Some(l) = lat {
                attribution.observe(AttributionPair::LatencyVsAcumenT2Hits, l, t2);
            }
        }
        if let Some(mhz) = extract_f64(obs, "accelerator.clock_mhz") {
            if let Some(f) = ph_clock.observe(mhz) {
                regime_shifts.push(NamedRegimeShift {
                    metric: "accelerator.clock_mhz".into(),
                    finding: f,
                });
            }
            if let Some(l) = lat {
                attribution.observe(AttributionPair::LatencyVsAccelClockMhz, l, mhz);
            }
        }
        if let Some(nll) = extract_f64(obs, "imprint.delta_nll_ub_unats")
            && let Some(f) = ph_nll.observe(nll)
        {
            regime_shifts.push(NamedRegimeShift {
                metric: "imprint.delta_nll_ub_unats".into(),
                finding: f,
            });
        }
        if let Some(ent) = extract_f64(obs, "acumen.top32_entropy_unats")
            && let Some(f) = ph_entropy.observe(ent)
        {
            regime_shifts.push(NamedRegimeShift {
                metric: "acumen.top32_entropy_unats".into(),
                finding: f,
            });
        }
        if let (Some(toks), Some(vsa)) = (
            extract_f64(obs, "tokens.total"),
            extract_f64(obs, "acumen.vsa_cycle_q16"),
        ) {
            attribution.observe(AttributionPair::TurnTokensVsVsaCycleQ16, toks, vsa);
        }
    }

    Ok(SovereignAnalysisReport {
        domain: "sovereign".into(),
        lineage,
        regime_shifts,
        attributions: attribution.summaries(),
        latency_p50_ms: sketch.quantile(0.50),
        latency_p95_ms: sketch.quantile(0.95),
        latency_p99_ms: sketch.quantile(0.99),
        latency_samples: sketch.count(),
    })
}

fn row_to_observation(domain: &str, row: &Value) -> SovereignObservation {
    let timestamp_ms = row.get("timestamp_ms").and_then(Value::as_i64).unwrap_or(0);
    let raw_attrs = row
        .get("attributes_json")
        .or_else(|| row.get("labels_json"))
        .and_then(Value::as_str)
        .unwrap_or("{}");
    let mut attributes = parse_json_attributes(raw_attrs);

    if domain == "traces"
        && let Some(dur) = row.get("duration_ms").and_then(Value::as_f64)
        && dur.is_finite()
    {
        attributes
            .entry("execution.duration_ms".into())
            .or_insert_with(|| dur.to_string());
    } else if domain == "metrics"
        && let Some(name) = row.get("name").and_then(Value::as_str)
        && let Some(val) = row.get("value").and_then(Value::as_f64)
        && val.is_finite()
    {
        attributes
            .entry(name.to_owned())
            .or_insert_with(|| val.to_string());
        if name.contains("latency_ms") {
            attributes
                .entry("execution.duration_ms".into())
                .or_insert_with(|| val.to_string());
        }
    }

    let correlation_id = attributes
        .get("correlation_id")
        .or_else(|| attributes.get("context_run_id"))
        .or_else(|| attributes.get("trace_id"))
        .cloned()
        .or_else(|| {
            row.get("trace_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();

    let host = row
        .get("host")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let slice = row
        .get("slice")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let unit = row
        .get("unit")
        .or_else(|| row.get("service"))
        .or_else(|| row.get("source"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    SovereignObservation {
        timestamp_ms,
        correlation_id,
        domain: domain.to_owned(),
        host,
        slice,
        unit,
        attributes,
    }
}

fn extract_f64(obs: &SovereignObservation, key: &str) -> Option<f64> {
    obs.attributes
        .get(key)?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}
