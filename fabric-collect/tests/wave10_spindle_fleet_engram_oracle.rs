use fabric::observation::{
    Data, Identity, MetricType, ObservationV3, REGISTRY_V3, StoredObservation, VERSION_V3,
};
use fabric::run::RunContext;
use fabric_collect::spindle_bridge::{
    IngestEnvelope, ingest_spindle_fleet_engram, observation_to_telemetry,
};
use fabric_core::conventions::{
    CORRELATION_ID, ENERGY_JOULES_PER_VERIFIED_TASK, ENERGY_JOULES_PER_VERIFIED_TASK_UJ,
    ENGRAM_NVME_PREFETCH_US, ENGRAM_OVERLAP_HIDDEN_PCT, ENGRAM_PAGE_CACHE_DELTA_BYTES,
    FLEET_ACTIVE_SLOTS, FLEET_CU_BURNED, FOUNDRY_ACHIEVED_TFLOPS, FOUNDRY_HBM_BW_GBPS,
    FOUNDRY_VRAM_ACTIVE_BYTES,
};
use fabric_core::fleet_engram::FleetEngramAlertKind;
use fabric_query::sovereign::{SovereignQuerySpec, execute_sovereign_lineage_query_sync};
use fabric_store::{CatalogStore, OlapParquetStore};
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

fn non_tmp_dir() -> TempDir {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let _ = fs::create_dir_all(&base);
    tempfile::tempdir_in(base).expect("create tempdir under CARGO_TARGET_TMPDIR")
}

fn make_spindle_obs(seq: u64, ts_ns: u64, run_id: &str, data: Data) -> StoredObservation {
    StoredObservation::V3(ObservationV3 {
        version: VERSION_V3,
        registry: REGISTRY_V3.into(),
        identity: Identity {
            producer: "signet-foundry".into(),
            generation: "w10-gen1".into(),
            sequence: seq,
        },
        timestamp_ns: ts_ns,
        resource: "colab-fleet.service".into(),
        context: RunContext {
            run_id: run_id.into(),
        },
        data,
    })
}

#[test]
fn spindle_ingests_colab_fleet_engram_and_joules_per_task_into_sovereign_lineage_and_alerts() {
    let run_id = "corr-w10-fleet-001";
    let base_ns: u64 = 1_770_000_000_000_000_000;

    let mut json_log_1 = serde_json::Map::new();
    json_log_1.insert(CORRELATION_ID.into(), serde_json::json!(run_id));
    json_log_1.insert(FOUNDRY_ACHIEVED_TFLOPS.into(), serde_json::json!(712.5));
    json_log_1.insert(FOUNDRY_HBM_BW_GBPS.into(), serde_json::json!(2_650.0));
    json_log_1.insert(
        FOUNDRY_VRAM_ACTIVE_BYTES.into(),
        serde_json::json!(68_000_000_000u64),
    );
    json_log_1.insert(FLEET_ACTIVE_SLOTS.into(), serde_json::json!(8u64));
    json_log_1.insert(FLEET_CU_BURNED.into(), serde_json::json!(920.0));
    json_log_1.insert(ENGRAM_OVERLAP_HIDDEN_PCT.into(), serde_json::json!(95.2));
    json_log_1.insert(ENGRAM_NVME_PREFETCH_US.into(), serde_json::json!(165.0));
    json_log_1.insert(
        ENGRAM_PAGE_CACHE_DELTA_BYTES.into(),
        serde_json::json!(0u64),
    );
    json_log_1.insert(
        ENERGY_JOULES_PER_VERIFIED_TASK_UJ.into(),
        serde_json::json!(2_500_000u64),
    );

    let mut json_log_2 = serde_json::Map::new();
    json_log_2.insert(CORRELATION_ID.into(), serde_json::json!(run_id));
    json_log_2.insert(FOUNDRY_ACHIEVED_TFLOPS.into(), serde_json::json!(687.5));
    json_log_2.insert(FLEET_CU_BURNED.into(), serde_json::json!(1_015.0));
    json_log_2.insert(
        ENGRAM_PAGE_CACHE_DELTA_BYTES.into(),
        serde_json::json!(8_192u64),
    );
    json_log_2.insert(
        ENERGY_JOULES_PER_VERIFIED_TASK.into(),
        serde_json::json!(3.5),
    );

    let observations = vec![
        make_spindle_obs(1, base_ns, run_id, Data::JsonLog { fields: json_log_1 }),
        make_spindle_obs(
            2,
            base_ns + 1_000_000_000,
            run_id,
            Data::JsonLog { fields: json_log_2 },
        ),
        make_spindle_obs(
            3,
            base_ns + 2_000_000_000,
            run_id,
            Data::Metric {
                name: ENGRAM_NVME_PREFETCH_US.into(),
                unit: "us".into(),
                value: 210.0,
                metric_type: MetricType::Gauge,
                reset: false,
            },
        ),
    ];

    // 1. Direct Spindle bridge aggregation.
    let summary = ingest_spindle_fleet_engram(&observations, "colab-fleet-01");
    assert!(!summary.is_healthy());
    assert!(summary.cu_ceiling_breached);
    assert!(summary.engram_page_cache_bounce_detected);
    assert_eq!(summary.max_active_slots, 8);
    assert_eq!(summary.max_vram_active_bytes, 68_000_000_000);
    assert!((summary.max_cu_burned - 1_015.0).abs() < 1e-9);
    assert_eq!(summary.max_engram_page_cache_delta_bytes, 8_192);
    assert_eq!(summary.engram_page_cache_bounce_events, 1);
    assert_eq!(summary.energy_verified_task_samples, 2);
    assert_eq!(summary.energy_joules_per_verified_task_total_uj, 6_000_000);
    assert_eq!(
        summary.energy_joules_per_verified_task_mean_uj,
        Some(3_000_000)
    );
    assert!(
        summary
            .alerts
            .iter()
            .any(|a| matches!(a.kind, FleetEngramAlertKind::CuCeilingExceeded { .. }))
    );
    assert!(summary.alerts.iter().any(|a| matches!(
        a.kind,
        FleetEngramAlertKind::EngramPageCacheBounce {
            max_delta_bytes: 8_192,
            bounce_events: 1
        }
    )));

    // 2. Persist through OLAP Parquet and verify end-to-end sovereign lineage & query report.
    let dir = non_tmp_dir();
    let catalog = CatalogStore::open(dir.path()).expect("open catalog");
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let mut logs = Vec::new();
    let mut metrics = Vec::new();
    for obs in &observations {
        match observation_to_telemetry(obs, "colab-fleet-01") {
            IngestEnvelope::Log(log) => logs.push(log),
            IngestEnvelope::Metric(metric) => metrics.push(metric),
            IngestEnvelope::Trace(_) => {}
        }
    }
    olap.write_logs(&logs).expect("write logs");
    olap.write_metrics(&metrics).expect("write metrics");

    let report = execute_sovereign_lineage_query_sync(
        dir.path(),
        &SovereignQuerySpec {
            correlation_id: Some(run_id.into()),
            since_ms: None,
            limit: 100,
        },
        &[],
        None,
    )
    .expect("execute sovereign lineage query");

    assert_eq!(report.lineage.joined_correlations, 1);
    let chain = &report.lineage.chains[0];
    assert_eq!(chain.nomos.fleet_active_slots, Some(8));
    assert_eq!(chain.nomos.foundry_vram_active_bytes, Some(68_000_000_000));
    assert!((chain.nomos.fleet_cu_burned.unwrap() - 1_015.0).abs() < 1e-9);
    assert!((chain.nomos.energy_joules_per_verified_task.unwrap() - 3.5).abs() < 1e-9);
    assert!((chain.acumen.engram_overlap_hidden_pct.unwrap() - 95.2).abs() < 1e-9);
    assert_eq!(chain.acumen.engram_page_cache_delta_bytes, Some(8_192));

    assert!(report.fleet_engram.cu_ceiling_breached);
    assert!(report.fleet_engram.engram_page_cache_bounce_detected);
    assert_eq!(
        report.fleet_engram.energy_joules_per_verified_task_total_uj,
        6_000_000
    );
    assert!(!report.silicon_health.is_healthy());
}
