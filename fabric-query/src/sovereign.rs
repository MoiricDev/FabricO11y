//! Bounded Sans-I/O columnar sovereign lineage, changepoint, silicon health, and bivariate attribution query.

use crate::unified::{QueryDomain, UnifiedQuerySpec, execute_unified_query_sync};
use fabric_core::conventions::{
    ENERGY_JOULES_PER_TOKEN, ENERGY_JOULES_PER_TOKEN_UJ, ENERGY_JOULES_PER_WARRANT,
    ENERGY_JOULES_PER_WARRANT_UJ, HARDWARE_ACCOMMODATION, HARDWARE_COMPONENT,
    HARDWARE_QUARANTINED_PAGES, HARDWARE_SMID_OR_CORE, HARDWARE_SYMPTOM, MESH_FALLBACK_T2_COUNT,
    MESH_RTT_US, MESH_TOPLOC_VERDICT, SILICON_PHASE,
};
use fabric_core::{
    AttributionFinding, AttributionPair, FastDDSketch, FleetEngramAggregator, FleetEngramSummary,
    HostSnapshot, MetricPoint, NamedRegimeShift, PageHinkleyCusum, StreamingBivariateAttribution,
};
use fabric_graph::{
    SovereignLineageReport, SovereignObservation, build_sovereign_lineage, parse_json_attributes,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// Wave 9 silicon phase, energy efficiency, mesh integrity, and hardware self-healing summary.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SiliconHealthSummary {
    pub silicon_phases: Vec<String>,
    pub hardware_symptoms: Vec<String>,
    pub hardware_accommodations: Vec<String>,
    pub max_quarantined_pages: u64,
    pub mesh_toploc_failures: u64,
    pub mesh_fallback_t2_total: u64,
    pub energy_joules_per_token_p50: Option<f64>,
    pub energy_joules_per_warrant_p50: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_joules_per_verified_task_p50: Option<f64>,
    pub mesh_rtt_us_p95: Option<f64>,
    #[serde(default)]
    pub fleet_cu_ceiling_breached: bool,
    #[serde(default)]
    pub engram_page_cache_bounce_events: u64,
}

impl SiliconHealthSummary {
    /// Returns `true` if no hardware symptoms, quarantined pages, TOPLOC failures,
    /// fleet CU ceiling breaches, or Engram page-cache bounces were observed.
    #[must_use]
    pub fn is_healthy(&self) -> bool {
        self.hardware_symptoms.is_empty()
            && self.max_quarantined_pages == 0
            && self.mesh_toploc_failures == 0
            && !self.fleet_cu_ceiling_breached
            && self.engram_page_cache_bounce_events == 0
    }
}

/// Query specification for `execute_sovereign_lineage_query`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SovereignQuerySpec {
    pub correlation_id: Option<String>,
    pub since_ms: Option<i64>,
    pub limit: usize,
}

/// Joined sovereign lineage, regime-shift, attribution, silicon health, and tail-latency report.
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
    #[serde(default)]
    pub silicon_health: SiliconHealthSummary,
    #[serde(default)]
    pub fleet_engram: FleetEngramSummary,
}

/// Read-only silicon, mesh, and hardware health summary over persisted OLAP telemetry.
///
/// Returns a clean empty summary without touching disk if the OLAP directory does not exist.
pub fn inspect_silicon_hardware_health(
    data_dir: &Path,
    limit: usize,
) -> Result<SiliconHealthSummary, String> {
    if !data_dir.join("olap").exists() {
        return Ok(SiliconHealthSummary::default());
    }
    let spec = SovereignQuerySpec {
        correlation_id: None,
        since_ms: None,
        limit: if limit == 0 {
            256
        } else {
            limit.clamp(1, 2000)
        },
    };
    let report = execute_sovereign_lineage_query_sync(data_dir, &spec, &[], None)?;
    Ok(report.silicon_health)
}

/// Executes bounded `logs`, `traces`, and `metrics` queries and joins sovereign lineage in `O(E log E)`.
pub async fn execute_sovereign_lineage_query(
    data_dir: &Path,
    spec: &SovereignQuerySpec,
    live_metrics: &[MetricPoint],
    host_snapshot: Option<&HostSnapshot>,
) -> Result<SovereignAnalysisReport, String> {
    execute_sovereign_lineage_query_sync(data_dir, spec, live_metrics, host_snapshot)
}

/// Synchronous entry point for `execute_sovereign_lineage_query` (zero async runtime dependency).
pub fn execute_sovereign_lineage_query_sync(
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

    let logs_res = execute_unified_query_sync(data_dir, &logs_spec, &[], None)?;
    let traces_res = execute_unified_query_sync(data_dir, &traces_spec, &[], None)?;
    let metrics_res =
        execute_unified_query_sync(data_dir, &metrics_spec, live_metrics, host_snapshot)?;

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
    let mut ph_joules = PageHinkleyCusum::new(0.05, 0.5, 5);
    let mut ph_mesh_rtt = PageHinkleyCusum::new(50.0, 500.0, 5);
    let mut jpt_sketch = FastDDSketch::<512>::default();
    let mut jpw_sketch = FastDDSketch::<512>::default();
    let mut mesh_rtt_sketch = FastDDSketch::<512>::default();
    let mut silicon_phases: BTreeSet<String> = BTreeSet::new();
    let mut hardware_symptoms: BTreeSet<String> = BTreeSet::new();
    let mut hardware_accommodations: BTreeSet<String> = BTreeSet::new();
    let mut max_quarantined_pages = 0u64;
    let mut mesh_toploc_failures = 0u64;
    let mut mesh_fallback_t2_total = 0u64;
    let mut regime_shifts = Vec::new();
    let mut attribution = StreamingBivariateAttribution::new();
    let mut fleet_engram_agg = FleetEngramAggregator::new();
    let snap_psi = host_snapshot.map(|s| s.psi.memory_some.avg10);

    for obs in &observations {
        let _ = fleet_engram_agg.observe_attributes(obs.timestamp_ms, &obs.attributes);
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
        if let Some(phase) = obs.attributes.get(SILICON_PHASE)
            && !phase.is_empty()
        {
            silicon_phases.insert(phase.clone());
        }
        if let Some(jpt) =
            extract_energy_joules(obs, ENERGY_JOULES_PER_TOKEN, ENERGY_JOULES_PER_TOKEN_UJ)
        {
            jpt_sketch.insert(jpt);
            if let Some(f) = ph_joules.observe(jpt) {
                regime_shifts.push(NamedRegimeShift {
                    metric: ENERGY_JOULES_PER_TOKEN.into(),
                    finding: f,
                });
            }
        }
        if let Some(jpw) =
            extract_energy_joules(obs, ENERGY_JOULES_PER_WARRANT, ENERGY_JOULES_PER_WARRANT_UJ)
        {
            jpw_sketch.insert(jpw);
        }
        if let Some(rtt) = extract_f64(obs, MESH_RTT_US) {
            mesh_rtt_sketch.insert(rtt);
            if let Some(f) = ph_mesh_rtt.observe(rtt) {
                regime_shifts.push(NamedRegimeShift {
                    metric: MESH_RTT_US.into(),
                    finding: f,
                });
            }
        }
        if let Some(verdict) = obs.attributes.get(MESH_TOPLOC_VERDICT)
            && !verdict.is_empty()
            && !verdict.eq_ignore_ascii_case("pass")
            && !verdict.eq_ignore_ascii_case("ok")
        {
            mesh_toploc_failures = mesh_toploc_failures.saturating_add(1);
        }
        if let Some(fb) = obs
            .attributes
            .get(MESH_FALLBACK_T2_COUNT)
            .and_then(|s| s.parse::<u64>().ok())
        {
            mesh_fallback_t2_total = mesh_fallback_t2_total.saturating_add(fb);
        }
        if let Some(symptom) = obs.attributes.get(HARDWARE_SYMPTOM)
            && !symptom.is_empty()
        {
            let comp = obs
                .attributes
                .get(HARDWARE_COMPONENT)
                .map_or("unknown", String::as_str);
            let loc = obs
                .attributes
                .get(HARDWARE_SMID_OR_CORE)
                .map(String::as_str);
            let label = match loc {
                Some(l) if !l.is_empty() => format!("{comp}:{symptom}@{l}"),
                _ => format!("{comp}:{symptom}"),
            };
            hardware_symptoms.insert(label);
        }
        if let Some(acc) = obs.attributes.get(HARDWARE_ACCOMMODATION)
            && !acc.is_empty()
        {
            hardware_accommodations.insert(acc.clone());
        }
        if let Some(qpages) = obs
            .attributes
            .get(HARDWARE_QUARANTINED_PAGES)
            .and_then(|s| s.parse::<u64>().ok())
        {
            max_quarantined_pages = max_quarantined_pages.max(qpages);
        }
    }

    let fleet_engram = fleet_engram_agg.finish();

    Ok(SovereignAnalysisReport {
        domain: "sovereign".into(),
        lineage,
        regime_shifts,
        attributions: attribution.summaries(),
        latency_p50_ms: sketch.quantile(0.50),
        latency_p95_ms: sketch.quantile(0.95),
        latency_p99_ms: sketch.quantile(0.99),
        latency_samples: sketch.count(),
        silicon_health: SiliconHealthSummary {
            silicon_phases: silicon_phases.into_iter().collect(),
            hardware_symptoms: hardware_symptoms.into_iter().collect(),
            hardware_accommodations: hardware_accommodations.into_iter().collect(),
            max_quarantined_pages,
            mesh_toploc_failures,
            mesh_fallback_t2_total,
            energy_joules_per_token_p50: jpt_sketch.quantile(0.50),
            energy_joules_per_warrant_p50: jpw_sketch.quantile(0.50),
            energy_joules_per_verified_task_p50: fleet_engram.energy_joules_per_verified_task_p50,
            mesh_rtt_us_p95: mesh_rtt_sketch.quantile(0.95),
            fleet_cu_ceiling_breached: fleet_engram.cu_ceiling_breached,
            engram_page_cache_bounce_events: fleet_engram.engram_page_cache_bounce_events,
        },
        fleet_engram,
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

fn extract_energy_joules(
    obs: &SovereignObservation,
    joules_key: &str,
    uj_key: &str,
) -> Option<f64> {
    extract_f64(obs, joules_key).or_else(|| extract_f64(obs, uj_key).map(|uj| uj * 1e-6))
}
