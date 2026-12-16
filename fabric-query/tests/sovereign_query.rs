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

fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = std::pin::pin!(fut);
    loop {
        match Pin::as_mut(&mut fut).poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

#[test]
fn sovereign_unified_and_lineage_queries_end_to_end() {
    block_on(sovereign_unified_and_lineage_queries_end_to_end_inner());
}
async fn sovereign_unified_and_lineage_queries_end_to_end_inner() {
    let dir = non_tmp_dir();
    let catalog = CatalogStore::open(dir.path()).unwrap();
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let now = fabric_store::now_unix_ms();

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

#[test]
fn wave9_silicon_energy_mesh_hardware_health_and_large_stream_quantiles() {
    use fabric_core::conventions::{
        ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM, ACUMEN_L2_PERSIST_BYTES, ACUMEN_QUEST_KV_RATIO_PPM,
        ACUMEN_SPEC_ACCEPT_LEN, ENERGY_JOULES_PER_TOKEN, ENERGY_JOULES_PER_WARRANT,
        HARDWARE_ACCOMMODATION, HARDWARE_COMPONENT, HARDWARE_QUARANTINED_PAGES,
        HARDWARE_SMID_OR_CORE, HARDWARE_SYMPTOM, MESH_FALLBACK_T2_COUNT, MESH_RTT_US,
        MESH_TOPLOC_VERDICT, SILICON_PHASE,
    };
    use fabric_query::sovereign::{
        execute_sovereign_lineage_query_sync, inspect_silicon_hardware_health,
    };
    use fabric_query::unified::execute_unified_query_sync;

    let dir = non_tmp_dir();
    let missing_dir = dir.path().join("nonexistent-store");
    let empty_health = inspect_silicon_hardware_health(&missing_dir, 64).unwrap();
    assert!(empty_health.is_healthy());
    assert!(
        !missing_dir.exists(),
        "inspect_silicon_hardware_health must not create directories"
    );

    let catalog = CatalogStore::open(dir.path()).unwrap();
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let now = fabric_store::now_unix_ms();

    // Seed 400 metrics to exercise the Exact -> FastDDSketch<512> transition (> 256 samples).
    let mut metrics = Vec::with_capacity(400);
    for i in 1..=400i64 {
        metrics.push(MetricPoint {
            timestamp_ms: now - (400 - i) * 100,
            name: "acumen.decode.latency_ms".into(),
            value: i as f64,
            host: "g15-01".into(),
            slice: "acumen.slice".into(),
            unit: "acumen.service".into(),
            pid: Some(1001),
            labels_json: serde_json::json!({
                "correlation_id": "corr-w9-1",
                SILICON_PHASE: "decode_knee",
                ENERGY_JOULES_PER_TOKEN: 0.42,
                ENERGY_JOULES_PER_WARRANT: 18.5,
            })
            .to_string(),
        });
    }
    olap.write_metrics(&metrics).unwrap();

    // Seed Wave 9 hardware self-healing and mesh TOPLOC telemetry logs.
    olap.write_logs(&[
        LogRecord {
            timestamp_ms: now - 2_000,
            level: "warn".into(),
            source: "acumen-health".into(),
            unit: "acumen.service".into(),
            message: "ABFT mismatch detected and accommodated".into(),
            attributes_json: serde_json::json!({
                "correlation_id": "corr-w9-1",
                SILICON_PHASE: "decode_knee",
                ENERGY_JOULES_PER_TOKEN: 0.38,
                ENERGY_JOULES_PER_WARRANT: 16.2,
                ACUMEN_L2_PERSIST_BYTES: 1_048_576,
                ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM: 620_000,
                ACUMEN_SPEC_ACCEPT_LEN: 3.25,
                ACUMEN_QUEST_KV_RATIO_PPM: 180_000,
                MESH_RTT_US: 420.0,
                MESH_TOPLOC_VERDICT: "mismatch",
                MESH_FALLBACK_T2_COUNT: 2,
                HARDWARE_COMPONENT: "gpu_sm",
                HARDWARE_SYMPTOM: "abft_mismatch",
                HARDWARE_SMID_OR_CORE: "sm:3",
                HARDWARE_ACCOMMODATION: "clock_ratchet_plus_45mhz",
                HARDWARE_QUARANTINED_PAGES: 2,
            })
            .to_string(),
        },
        LogRecord {
            timestamp_ms: now - 1_000,
            level: "info".into(),
            source: "acumen-health".into(),
            unit: "acumen.service".into(),
            message: "healthy mesh step".into(),
            attributes_json: serde_json::json!({
                "correlation_id": "corr-w9-1",
                MESH_RTT_US: 310.0,
                MESH_TOPLOC_VERDICT: "pass",
                MESH_FALLBACK_T2_COUNT: 0,
            })
            .to_string(),
        },
    ])
    .unwrap();

    // 1. Large-stream quantile query (> 256 samples -> FastDDSketch<512>).
    let q_res = execute_unified_query_sync(
        dir.path(),
        &UnifiedQuerySpec {
            domain: QueryDomain::Metrics,
            where_clauses: vec![
                "name=acumen.decode.latency_ms".into(),
                format!("{ENERGY_JOULES_PER_TOKEN}<=0.5"),
            ],
            group_by: vec!["name".into()],
            agg_specs: vec![
                "count".into(),
                "p50:value".into(),
                "p95:value".into(),
                "p99:value".into(),
            ],
            limit: 10,
            ..Default::default()
        },
        &[],
        None,
    )
    .unwrap();
    assert_eq!(q_res.row_count, 1);
    assert_eq!(q_res.rows[0]["count"].as_i64(), Some(400));
    let p50 = q_res.rows[0]["p50_value"].as_f64().unwrap();
    let p95 = q_res.rows[0]["p95_value"].as_f64().unwrap();
    let p99 = q_res.rows[0]["p99_value"].as_f64().unwrap();
    assert!((p50 - 200.5).abs() <= 5.0, "p50={p50}");
    assert!((p95 - 380.0).abs() <= 10.0, "p95={p95}");
    assert!((p99 - 396.0).abs() <= 10.0, "p99={p99}");

    // 2. Unified query filters on Wave 9 hardware and mesh conventions.
    let fault_logs = execute_unified_query_sync(
        dir.path(),
        &UnifiedQuerySpec {
            domain: QueryDomain::Logs,
            where_clauses: vec![
                format!("{HARDWARE_QUARANTINED_PAGES}>=1"),
                format!("{MESH_TOPLOC_VERDICT}=mismatch"),
            ],
            ..Default::default()
        },
        &[],
        None,
    )
    .unwrap();
    assert_eq!(fault_logs.row_count, 1);

    // 3. Sovereign lineage + SiliconHealthSummary captures all 15 Wave 9 fields.
    let report = execute_sovereign_lineage_query_sync(
        dir.path(),
        &SovereignQuerySpec {
            correlation_id: Some("corr-w9-1".into()),
            since_ms: Some(now - 60_000),
            limit: 500,
        },
        &[],
        None,
    )
    .unwrap();
    assert_eq!(report.lineage.chains.len(), 1);
    let chain = &report.lineage.chains[0];
    assert_eq!(chain.nomos.silicon_phase.as_deref(), Some("decode_knee"));
    assert_eq!(chain.nomos.hardware_component.as_deref(), Some("gpu_sm"));
    assert_eq!(
        chain.nomos.hardware_symptom.as_deref(),
        Some("abft_mismatch")
    );
    assert_eq!(chain.nomos.hardware_smid_or_core.as_deref(), Some("sm:3"));
    assert_eq!(
        chain.nomos.hardware_accommodation.as_deref(),
        Some("clock_ratchet_plus_45mhz")
    );
    assert_eq!(chain.nomos.hardware_quarantined_pages, Some(2));
    assert_eq!(chain.acumen.l2_persist_bytes, Some(1_048_576));
    assert_eq!(chain.acumen.elastic_t0_fastpath_ratio_ppm, Some(620_000));
    assert_eq!(chain.acumen.spec_accept_len, Some(3.25));
    assert_eq!(chain.acumen.quest_kv_ratio_ppm, Some(180_000));
    assert_eq!(chain.acumen.mesh_fallback_t2_count, Some(0));

    assert!(!report.silicon_health.is_healthy());
    assert_eq!(report.silicon_health.max_quarantined_pages, 2);
    assert_eq!(report.silicon_health.mesh_toploc_failures, 1);
    assert_eq!(report.silicon_health.mesh_fallback_t2_total, 2);
    assert!(
        report
            .silicon_health
            .hardware_symptoms
            .contains(&"gpu_sm:abft_mismatch@sm:3".to_owned())
    );
    assert!(
        report
            .silicon_health
            .hardware_accommodations
            .contains(&"clock_ratchet_plus_45mhz".to_owned())
    );
}

#[test]
fn hexcore_microjoules_and_imprint_lora_populate_sovereign_health_and_lineage() {
    use fabric_core::conventions::{
        ENERGY_JOULES_PER_TOKEN_UJ, ENERGY_JOULES_PER_WARRANT_UJ, IMPRINT_LORA_SHA256,
    };
    use fabric_query::sovereign::execute_sovereign_lineage_query_sync;

    let dir = non_tmp_dir();
    let catalog = CatalogStore::open(dir.path()).unwrap();
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let now = fabric_store::now_unix_ms();

    olap.write_logs(&[LogRecord {
        timestamp_ms: now - 1_000,
        level: "info".into(),
        source: "hexcore".into(),
        unit: "hexcore.service".into(),
        message: "warranted turn energy telemetry".into(),
        attributes_json: serde_json::json!({
            "correlation_id": "corr-hc-uj",
            ENERGY_JOULES_PER_TOKEN_UJ: 420_000,
            ENERGY_JOULES_PER_WARRANT_UJ: 18_500_000,
            IMPRINT_LORA_SHA256: "imprint-capsule-sha256",
            HEXCORE_WARRANT_STATUS: "granted",
        })
        .to_string(),
    }])
    .unwrap();

    let report = execute_sovereign_lineage_query_sync(
        dir.path(),
        &SovereignQuerySpec {
            correlation_id: Some("corr-hc-uj".into()),
            since_ms: Some(now - 60_000),
            limit: 64,
        },
        &[],
        None,
    )
    .unwrap();

    assert_eq!(report.lineage.chains.len(), 1);
    let chain = &report.lineage.chains[0];
    let jpt = chain.nomos.energy_joules_per_token.expect("jpt from _uj");
    let jpw = chain.nomos.energy_joules_per_warrant.expect("jpw from _uj");
    assert!((jpt - 0.42).abs() < 1e-9, "jpt={jpt}");
    assert!((jpw - 18.5).abs() < 1e-9, "jpw={jpw}");
    assert_eq!(
        chain.imprint.lora_sha256.as_deref(),
        Some("imprint-capsule-sha256")
    );
    let p50_jpt = report
        .silicon_health
        .energy_joules_per_token_p50
        .expect("p50 jpt");
    let p50_jpw = report
        .silicon_health
        .energy_joules_per_warrant_p50
        .expect("p50 jpw");
    assert!((p50_jpt - 0.42).abs() < 0.01, "p50_jpt={p50_jpt}");
    assert!((p50_jpw - 18.5).abs() < 0.2, "p50_jpw={p50_jpw}");
}
