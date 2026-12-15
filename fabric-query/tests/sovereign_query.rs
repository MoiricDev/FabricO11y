use chrono::Utc;
use fabric_core::conventions::{
    ACCELERATOR_CLOCK_MHZ, ACUMEN_D8_HASH, ACUMEN_LORA_SHA256, ACUMEN_ROUTER_DISPERSION_PPM,
    ACUMEN_T0_HITS, ACUMEN_T1_HITS, ACUMEN_T2_HITS, ACUMEN_TOP32_ENTROPY_UNATS,
    ACUMEN_VSA_CYCLE_Q16, HEXCORE_VOC_ACTION, HEXCORE_WARRANT_STATUS, IMPRINT_CANARY_VERDICT,
    IMPRINT_DELTA_NLL_UB_UNATS,
};
use fabric_core::{HostSnapshot, LogRecord, MetricPoint, TraceSpanRecord};
use fabric_query::sovereign::{
    SovereignAnalysisReport, SovereignQuerySpec, execute_sovereign_lineage_query,
};
use fabric_query::unified::{QueryDomain, UnifiedQuerySpec, execute_unified_query};
use fabric_store::{CatalogStore, OlapParquetStore};
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

fn non_tmp_dir() -> TempDir {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let _ = fs::create_dir_all(&base);
    tempfile::tempdir_in(base).expect("create tempdir under CARGO_TARGET_TMPDIR")
}

#[tokio::test]
async fn sovereign_unified_and_lineage_queries_end_to_end() {
    let dir = non_tmp_dir();
    let catalog = CatalogStore::open(dir.path()).unwrap();
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let now = Utc::now().timestamp_millis();

    let mut logs = Vec::new();
    let mut traces = Vec::new();
    let mut metrics = Vec::new();

    for idx in 0..20i64 {
        let ts = now - (20 - idx) * 1_000;
        let t2_hits = if idx < 10 { 0 } else { 3 };
        let clock_mhz = if idx < 10 { 1800 } else { 900 };
        let latency_ms = if idx < 10 {
            12.0 + (idx as f64) * 0.5
        } else {
            45.0 + (idx as f64) * 2.0
        };

        logs.push(LogRecord {
            timestamp_ms: ts,
            level: "info".into(),
            source: "acumen".into(),
            unit: "acumen.service".into(),
            message: format!("sovereign turn {idx}"),
            attributes_json: serde_json::json!({
                "correlation_id": "corr-sov-1",
                ACUMEN_T0_HITS: 25 + idx,
                ACUMEN_T1_HITS: 4,
                ACUMEN_T2_HITS: t2_hits,
                ACUMEN_TOP32_ENTROPY_UNATS: 1_200_000 + idx * 50_000,
                ACUMEN_ROUTER_DISPERSION_PPM: 750_000,
                ACUMEN_VSA_CYCLE_Q16: 65_536 + idx * 1024,
                ACUMEN_LORA_SHA256: "abc123lora",
                ACUMEN_D8_HASH: "d8hash-99",
                HEXCORE_WARRANT_STATUS: "granted",
                HEXCORE_VOC_ACTION: "admit",
                IMPRINT_DELTA_NLL_UB_UNATS: 32_000 + idx * 1_000,
                IMPRINT_CANARY_VERDICT: "pass",
                ACCELERATOR_CLOCK_MHZ: clock_mhz,
            })
            .to_string(),
        });

        traces.push(TraceSpanRecord {
            timestamp_ms: ts,
            trace_id: "trace-sov-1".into(),
            span_id: format!("span-{idx}"),
            parent_span_id: None,
            name: "sovereign.turn".into(),
            service: "acumen".into(),
            duration_ms: latency_ms,
            status: "ok".into(),
            attributes_json: serde_json::json!({
                "correlation_id": "corr-sov-1",
                "nomos.gate": "G-01",
                ACCELERATOR_CLOCK_MHZ: clock_mhz,
                ACUMEN_T2_HITS: t2_hits,
                ACUMEN_LORA_SHA256: "abc123lora",
                HEXCORE_WARRANT_STATUS: "granted",
            })
            .to_string(),
        });

        metrics.push(MetricPoint {
            timestamp_ms: ts,
            name: "acumen.turn.latency_ms".into(),
            value: latency_ms,
            host: "fedora-blade".into(),
            slice: "sovereign.slice".into(),
            unit: "acumen.service".into(),
            pid: Some(4242),
            labels_json: serde_json::json!({
                "correlation_id": "corr-sov-1",
                ACUMEN_T2_HITS: t2_hits,
                ACCELERATOR_CLOCK_MHZ: clock_mhz,
            })
            .to_string(),
        });
    }

    olap.write_logs(&logs).unwrap();
    olap.write_traces(&traces).unwrap();
    olap.write_metrics(&metrics).unwrap();

    // 1. Unified query filters and aggregates on sovereign attributes.
    let unified = execute_unified_query(
        dir.path(),
        &UnifiedQuerySpec {
            domain: QueryDomain::Logs,
            since_ms: Some(now - 60_000),
            where_clauses: vec![
                format!("{ACUMEN_T2_HITS}>=2"),
                format!("{HEXCORE_WARRANT_STATUS}=granted"),
            ],
            group_by: vec!["unit".into()],
            agg_specs: vec!["count".into()],
            limit: 50,
        },
        &[],
        None,
    )
    .await
    .unwrap();
    assert_eq!(unified.row_count, 1);
    assert_eq!(unified.rows[0]["unit"], "acumen.service");
    assert_eq!(unified.rows[0]["count"].as_i64(), Some(10));

    // 2. Sovereign lineage query returns joined 4-stage lineage, shifts, attributions, and quantiles.
    let snapshot = HostSnapshot {
        timestamp_unix_ms: now,
        hostname: "fedora-blade".into(),
        ..Default::default()
    };
    let report: SovereignAnalysisReport = execute_sovereign_lineage_query(
        dir.path(),
        &SovereignQuerySpec {
            correlation_id: Some("corr-sov-1".into()),
            since_ms: Some(now - 60_000),
            limit: 100,
        },
        &metrics,
        Some(&snapshot),
    )
    .await
    .unwrap();

    let lineage_json = serde_json::to_string(&report.lineage).unwrap();
    assert!(lineage_json.contains("corr-sov-1"));
    assert!(lineage_json.contains("abc123lora"));

    assert!(report.latency_samples >= 20);
    let p50 = report.latency_p50_ms.expect("p50 present");
    let p95 = report.latency_p95_ms.expect("p95 present");
    let p99 = report.latency_p99_ms.expect("p99 present");
    assert!(p50 <= p95 && p95 <= p99, "expected p50 <= p95 <= p99");
    assert!(
        !report.regime_shifts.is_empty() || !report.attributions.is_empty(),
        "expected regime_shifts or attributions in SovereignAnalysisReport"
    );
}
