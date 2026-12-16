//! CLI handlers and deterministic table/JSON surfacing for `fabric query sovereign` and `fabric drift --sovereign`.

use fabric_core::{
    DriftReport, HostSnapshot, MetricPoint, PillarFinding, PillarKind, Severity, StorageLayout,
};
use fabric_graph::SovereignLineageReport;
use fabric_query::sovereign::{
    SiliconHealthSummary, SovereignAnalysisReport, SovereignQuerySpec,
    execute_sovereign_lineage_query_sync,
};
use fabric_query::unified::parse_duration_ms;
use serde::Serialize;

/// JSON payload emitted by `fabric drift --sovereign --json`.
#[derive(Debug, Serialize)]
pub struct SovereignDriftPayload {
    #[serde(flatten)]
    pub drift: DriftReport,
    pub sovereign_lineage: SovereignLineageReport,
    pub latency_p50_ms: Option<f64>,
    pub latency_p95_ms: Option<f64>,
    pub latency_p99_ms: Option<f64>,
    pub latency_samples: u64,
    pub silicon_health: SiliconHealthSummary,
}

/// Builds a `SovereignQuerySpec` from CLI arguments in `O(1)` time.
pub fn build_sovereign_query_spec(
    now_ms: i64,
    since: Option<&str>,
    correlation_id: Option<&str>,
    limit: usize,
) -> Result<SovereignQuerySpec, String> {
    let since_ms = match since {
        Some(raw) => Some(now_ms.saturating_sub(parse_duration_ms(raw)?)),
        None => None,
    };
    Ok(SovereignQuerySpec {
        correlation_id: clean_opt(correlation_id),
        since_ms,
        limit,
    })
}

/// Runs `execute_sovereign_lineage_query_sync` and applies optional CLI warrant/canary post-filters.
pub fn run_sovereign_query(
    layout: &StorageLayout,
    spec: &SovereignQuerySpec,
    warrant_status: Option<&str>,
    canary_verdict: Option<&str>,
    live_metrics: &[MetricPoint],
    host_snapshot: Option<&HostSnapshot>,
) -> Result<SovereignAnalysisReport, String> {
    let mut report =
        execute_sovereign_lineage_query_sync(layout.data_dir(), spec, live_metrics, host_snapshot)?;
    if let Some(ws) = clean_opt(warrant_status) {
        report
            .lineage
            .chains
            .retain(|c| c.hexcore.warrant_status.as_deref() == Some(ws.as_str()));
    }
    if let Some(cv) = clean_opt(canary_verdict) {
        report
            .lineage
            .chains
            .retain(|c| c.imprint.canary_verdict.as_deref() == Some(cv.as_str()));
    }
    report.lineage.joined_correlations = report.lineage.chains.len();
    Ok(report)
}

/// Merges sovereign changepoint, attribution, silicon/hardware health, and lineage findings into `DriftReport`.
pub fn run_sovereign_drift(
    layout: &StorageLayout,
    mut drift: DriftReport,
    spec: &SovereignQuerySpec,
    pillar_filter: Option<PillarKind>,
    host_snapshot: Option<&HostSnapshot>,
) -> Result<SovereignDriftPayload, String> {
    let analysis =
        execute_sovereign_lineage_query_sync(layout.data_dir(), spec, &[], host_snapshot)?;
    let include_dist = pillar_filter.is_none_or(|p| p == PillarKind::Distribution);

    if include_dist {
        for shift in &analysis.regime_shifts {
            drift.findings.push(PillarFinding {
                pillar: PillarKind::Distribution.to_string(),
                severity: Severity::Warn.to_string(),
                target: format!("changepoint:{}", shift.metric),
                summary: format!(
                    "regime shift {} on {} (est={:+.3}, cusum={:.2}, onset={})",
                    shift.finding.direction,
                    shift.metric,
                    shift.finding.shift_estimate,
                    shift.finding.cusum_score,
                    shift.finding.samples_since_onset
                ),
                metric_value: shift.finding.cusum_score,
                threshold_value: shift.finding.shift_estimate.abs(),
            });
            drift.regime_shifts.push(shift.clone());
        }
        for attr in &analysis.attributions {
            if attr.samples >= 2 {
                drift.attributions.push(attr.clone());
            }
            if attr.samples >= 5
                && let Some(r2) = attr.r_squared
                && r2 >= 0.50
            {
                drift.findings.push(PillarFinding {
                    pillar: PillarKind::Distribution.to_string(),
                    severity: Severity::Info.to_string(),
                    target: format!("attribution:{}:{}", attr.x_metric, attr.y_metric),
                    summary: format!(
                        "correlated {} vs {} (r={:.3}, r2={:.3}, n={})",
                        attr.x_metric,
                        attr.y_metric,
                        attr.pearson_r.unwrap_or(0.0),
                        r2,
                        attr.samples
                    ),
                    metric_value: r2,
                    threshold_value: 0.50,
                });
            }
        }
        for symptom in &analysis.silicon_health.hardware_symptoms {
            let acc = if analysis.silicon_health.hardware_accommodations.is_empty() {
                "none".to_owned()
            } else {
                analysis.silicon_health.hardware_accommodations.join(",")
            };
            drift.findings.push(PillarFinding {
                pillar: PillarKind::Distribution.to_string(),
                severity: Severity::Warn.to_string(),
                target: format!("hardware:{symptom}"),
                summary: format!(
                    "silicon hardware fault {symptom} (accommodations={acc}, quarantined_pages={})",
                    analysis.silicon_health.max_quarantined_pages
                ),
                metric_value: analysis.silicon_health.max_quarantined_pages as f64,
                threshold_value: 0.0,
            });
        }
        if analysis.silicon_health.max_quarantined_pages > 0 {
            drift.findings.push(PillarFinding {
                pillar: PillarKind::Distribution.to_string(),
                severity: Severity::Critical.to_string(),
                target: "hardware:quarantined_pages".into(),
                summary: format!(
                    "non-ECC VRAM page quarantine active ({} pages retired)",
                    analysis.silicon_health.max_quarantined_pages
                ),
                metric_value: analysis.silicon_health.max_quarantined_pages as f64,
                threshold_value: 0.0,
            });
        }
        if analysis.silicon_health.mesh_toploc_failures > 0 {
            drift.findings.push(PillarFinding {
                pillar: PillarKind::Distribution.to_string(),
                severity: Severity::Critical.to_string(),
                target: "mesh:toploc_verdict".into(),
                summary: format!(
                    "TOPLOC-D8 commitment failures detected ({} failed, fallback_t2={})",
                    analysis.silicon_health.mesh_toploc_failures,
                    analysis.silicon_health.mesh_fallback_t2_total
                ),
                metric_value: analysis.silicon_health.mesh_toploc_failures as f64,
                threshold_value: 0.0,
            });
        }
        for alert in &analysis.fleet_engram.alerts {
            drift.findings.push(PillarFinding {
                pillar: PillarKind::Distribution.to_string(),
                severity: alert.severity.to_string(),
                target: alert.target.clone(),
                summary: alert.summary.clone(),
                metric_value: alert.metric_value,
                threshold_value: alert.threshold_value,
            });
        }
    }

    recompute_drift_counts(&mut drift);

    Ok(SovereignDriftPayload {
        drift,
        sovereign_lineage: analysis.lineage,
        latency_p50_ms: analysis.latency_p50_ms,
        latency_p95_ms: analysis.latency_p95_ms,
        latency_p99_ms: analysis.latency_p99_ms,
        latency_samples: analysis.latency_samples,
        silicon_health: analysis.silicon_health,
    })
}

/// Prints deterministic aligned tables for `fabric query sovereign --table`.
pub fn print_sovereign_query_table(report: &SovereignAnalysisReport) {
    println!(
        "SOVEREIGN observations={} chains={} unlinked={} latency_samples={} p50={:.2}ms p95={:.2}ms p99={:.2}ms",
        report.lineage.total_observations,
        report.lineage.joined_correlations,
        report.lineage.unlinked_observations,
        report.latency_samples,
        report.latency_p50_ms.unwrap_or(0.0),
        report.latency_p95_ms.unwrap_or(0.0),
        report.latency_p99_ms.unwrap_or(0.0),
    );
    print_lineage_chains(&report.lineage);
    print_silicon_health(&report.silicon_health);
    print_regime_shifts(&report.regime_shifts);
    print_attributions(&report.attributions);
}

/// Prints deterministic aligned tables for `fabric drift --sovereign --table`.
pub fn print_sovereign_drift_table(payload: &SovereignDriftPayload) {
    println!(
        "DRIFT findings={} critical={} warn={} info={} sovereign_chains={}",
        payload.drift.total_findings,
        payload.drift.critical_count,
        payload.drift.warn_count,
        payload.drift.info_count,
        payload.sovereign_lineage.joined_correlations
    );
    println!(
        "{:<14} {:<10} {:<28} SUMMARY",
        "PILLAR", "SEVERITY", "TARGET"
    );
    for f in &payload.drift.findings {
        println!(
            "{:<14} {:<10} {:<28} {}",
            f.pillar, f.severity, f.target, f.summary
        );
    }
    print_lineage_chains(&payload.sovereign_lineage);
    print_silicon_health(&payload.silicon_health);
    print_regime_shifts(&payload.drift.regime_shifts);
    print_attributions(&payload.drift.attributions);
}

fn print_silicon_health(health: &SiliconHealthSummary) {
    let phases = if health.silicon_phases.is_empty() {
        "-".to_owned()
    } else {
        health.silicon_phases.join(",")
    };
    let symptoms = if health.hardware_symptoms.is_empty() {
        "none".to_owned()
    } else {
        health.hardware_symptoms.join(",")
    };
    println!(
        "\nSILICON & HARDWARE HEALTH phases={} j_per_tok_p50={:.4} j_per_warrant_p50={:.4} mesh_rtt_p95_us={:.1} toploc_fail={} fallback_t2={} quarantined_pages={} symptoms={}",
        phases,
        health.energy_joules_per_token_p50.unwrap_or(0.0),
        health.energy_joules_per_warrant_p50.unwrap_or(0.0),
        health.mesh_rtt_us_p95.unwrap_or(0.0),
        health.mesh_toploc_failures,
        health.mesh_fallback_t2_total,
        health.max_quarantined_pages,
        symptoms,
    );
}

fn print_lineage_chains(lineage: &SovereignLineageReport) {
    println!(
        "\nSOVEREIGN LINEAGE ({} chains)",
        lineage.joined_correlations
    );
    println!(
        "{:<24} {:<8} {:<12} {:<12} {:<14} EDGES",
        "CORRELATION_ID", "OBS", "WARRANT", "CANARY", "LORA_SHA256"
    );
    for c in &lineage.chains {
        let warrant = c.hexcore.warrant_status.as_deref().unwrap_or("-");
        let canary = c.imprint.canary_verdict.as_deref().unwrap_or("-");
        let lora = c
            .acumen
            .lora_sha256
            .as_deref()
            .or(c.imprint.lora_sha256.as_deref())
            .unwrap_or("-");
        println!(
            "{:<24} {:<8} {:<12} {:<12} {:<14} {}",
            c.correlation_id,
            c.observation_count,
            warrant,
            canary,
            lora,
            c.edges.len()
        );
    }
}

fn print_regime_shifts(shifts: &[fabric_core::NamedRegimeShift]) {
    println!("\nREGIME SHIFTS ({})", shifts.len());
    println!(
        "{:<28} {:<8} {:<12} {:<12} ONSET",
        "METRIC", "DIR", "SHIFT_EST", "CUSUM"
    );
    for s in shifts {
        println!(
            "{:<28} {:<8} {:<12.3} {:<12.3} {}",
            s.metric,
            s.finding.direction,
            s.finding.shift_estimate,
            s.finding.cusum_score,
            s.finding.samples_since_onset
        );
    }
}

fn print_attributions(attrs: &[fabric_core::AttributionFinding]) {
    println!("\nATTRIBUTIONS ({})", attrs.len());
    println!(
        "{:<20} {:<24} {:<8} {:<10} {:<10} BETA",
        "X_METRIC", "Y_METRIC", "SAMPLES", "PEARSON_R", "R_SQUARED"
    );
    for a in attrs {
        println!(
            "{:<20} {:<24} {:<8} {:<10.3} {:<10.3} {:.3}",
            a.x_metric,
            a.y_metric,
            a.samples,
            a.pearson_r.unwrap_or(0.0),
            a.r_squared.unwrap_or(0.0),
            a.slope_beta.unwrap_or(0.0),
        );
    }
}

fn recompute_drift_counts(drift: &mut DriftReport) {
    let mut critical = 0usize;
    let mut warn = 0usize;
    let mut info = 0usize;
    for f in &drift.findings {
        match f.severity.as_str() {
            "critical" => critical += 1,
            "warn" => warn += 1,
            _ => info += 1,
        }
    }
    drift.total_findings = drift.findings.len();
    drift.critical_count = critical;
    drift.warn_count = warn;
    drift.info_count = info;
}

fn clean_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
