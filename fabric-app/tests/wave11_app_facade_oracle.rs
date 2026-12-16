use fabric_app::FabricApp;
use fabric_core::attribution::AttributionPair;
use fabric_core::conventions::FOUNDRY_ACHIEVED_TFLOPS;
use fabric_core::fleet_engram::{FLEET_CU_CEILING, FleetEngramSample};
use fabric_core::query_spec::{QueryDomain, UnifiedQuerySpec};
use fabric_ports::{
    ColumnarQueryRequest, ColumnarQuerySummary, DriftEvaluationOutcome, DriftEvaluationPort,
    DriftEvaluationRequest, FleetTelemetryPage, FleetTelemetryPort, FleetTelemetryQuery,
    IngestedReceiptRecord, LineageQueryRequest, LineageQuerySummary, PortError, ReceiptIngestAck,
    ReceiptIngestPort, ReceiptKind, TelemetryMetricSample, TelemetryQueryPort,
};

struct MemoryReceiptSink {
    stored: Vec<IngestedReceiptRecord>,
}

impl ReceiptIngestPort for MemoryReceiptSink {
    fn record_receipt(
        &mut self,
        receipt: &IngestedReceiptRecord,
    ) -> Result<ReceiptIngestAck, PortError> {
        let duplicate = self
            .stored
            .iter()
            .any(|r| r.receipt_sha256 == receipt.receipt_sha256);
        if !duplicate {
            self.stored.push(receipt.clone());
        }
        Ok(ReceiptIngestAck {
            receipt_sha256: receipt.receipt_sha256,
            stored_seq: self.stored.len() as u64,
            duplicate,
        })
    }
}

struct StubTelemetryPort;

impl FleetTelemetryPort for StubTelemetryPort {
    fn fetch_telemetry(
        &self,
        query: &FleetTelemetryQuery,
    ) -> Result<FleetTelemetryPage, PortError> {
        let metrics = vec![TelemetryMetricSample {
            timestamp_ms: query.since_ms.unwrap_or(1_760_000_000_000),
            name: FOUNDRY_ACHIEVED_TFLOPS.into(),
            value: 410.0,
            slice: "fabrico11y.slice".into(),
        }];
        Ok(FleetTelemetryPage {
            total_matched: metrics.len(),
            metrics,
        })
    }
}

impl DriftEvaluationPort for StubTelemetryPort {
    fn evaluate_drift(
        &self,
        request: &DriftEvaluationRequest,
    ) -> Result<DriftEvaluationOutcome, PortError> {
        let summary = FabricApp::summarize_quantiles(&request.current_samples);
        let shifts = FabricApp::detect_regime_shifts(&request.current_samples, 0.5, 5.0, 3);
        Ok(DriftEvaluationOutcome {
            target: request.target.clone(),
            p95_current: summary.p95,
            regime_shift_detected: !shifts.is_empty(),
            max_z_score: if shifts.is_empty() { 0.5 } else { 4.2 },
            healthy: shifts.is_empty(),
            summary: format!("evaluated {} samples", request.current_samples.len()),
        })
    }
}

impl TelemetryQueryPort for StubTelemetryPort {
    fn execute_columnar_query(
        &self,
        request: &ColumnarQueryRequest,
    ) -> Result<ColumnarQuerySummary, PortError> {
        let domain = request
            .domain
            .parse::<QueryDomain>()
            .map_err(PortError::InvalidInput)?;
        let spec = UnifiedQuerySpec {
            domain,
            since_ms: request.since_ms,
            where_clauses: request.where_clauses.clone(),
            group_by: Vec::new(),
            agg_specs: Vec::new(),
            limit: request.limit,
        };
        let sql = FabricApp::compile_unified_query(&spec, Some("timestamp_ms DESC"))?;
        Ok(ColumnarQuerySummary {
            domain: request.domain.clone(),
            compiled_sql: sql,
            row_count: 1,
        })
    }

    fn query_lineage(
        &self,
        request: &LineageQueryRequest,
    ) -> Result<LineageQuerySummary, PortError> {
        Ok(LineageQuerySummary {
            target: request.target.clone(),
            matched_roots: 1,
            node_count: 4,
            edge_count: 3,
        })
    }
}

#[test]
fn fabric_app_covers_all_core_and_port_capabilities_sans_io() {
    let caps = FabricApp::capabilities();
    assert!(caps.len() >= 12);
    for required_id in [
        "admission-kernel",
        "sans-io-calendar",
        "fast-ddsketch",
        "changepoint-cusum",
        "bivariate-attribution",
        "path-policy",
        "telemetry-conventions",
        "fleet-engram-telemetry",
        "signet-receipt-ingest",
        "sovereign-causal-lineage",
        "arrow-ipc-schemas",
        "columnar-query-engine",
    ] {
        assert!(
            caps.iter().any(|c| c.id == required_id),
            "FabricApp::capabilities missing {required_id}"
        );
    }

    // 1. admission-kernel
    assert_eq!(FabricApp::reserve_admission_slot(1, 64, 32).unwrap(), 32);
    assert!(matches!(
        FabricApp::reserve_admission_slot(1, 16, 32),
        Err(PortError::CapacityExceeded)
    ));

    // 2. sans-io-calendar
    assert_eq!(
        FabricApp::format_rfc3339_ns(0),
        "1970-01-01T00:00:00.000000000Z"
    );

    // 3. fast-ddsketch
    let q = FabricApp::summarize_quantiles(&[
        10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0,
    ]);
    assert_eq!(q.count, 10);
    assert!(q.p95.unwrap() >= 85.0);

    // 4. changepoint-cusum
    let mut series = vec![10.0; 8];
    series.extend([50.0; 10]);
    let shifts = FabricApp::detect_regime_shifts(&series, 0.5, 10.0, 5);
    assert!(!shifts.is_empty(), "expected regime shift on +40 step");

    // 5. bivariate-attribution
    let attr = FabricApp::attribute_bivariate(
        AttributionPair::LatencyVsPsiMemSome,
        &[(1.0, 2.0), (2.0, 4.0), (3.0, 6.0), (4.0, 8.0)],
    );
    assert!(attr.pearson_r.unwrap() > 0.99);

    // 6. path-policy
    assert!(FabricApp::validate_storage_path("/data/fabrico11y").is_ok());
    assert!(FabricApp::validate_storage_path("/tmp/forbidden").is_err());

    // 7. telemetry-conventions
    assert!(FabricApp::telemetry_conventions().contains(&FOUNDRY_ACHIEVED_TFLOPS));

    // 8. fleet-engram-telemetry
    let fleet = FabricApp::aggregate_fleet_engram(
        &[FleetEngramSample {
            timestamp_ms: 1_760_000_000_000,
            foundry_achieved_tflops: Some(500.0),
            fleet_active_slots: Some(2),
            fleet_cu_burned: Some(250.0),
            engram_page_cache_delta_bytes: Some(0),
            energy_joules_per_verified_task_uj: Some(2_500_000),
            ..Default::default()
        }],
        FLEET_CU_CEILING,
    );
    assert!(fleet.is_healthy());
    assert_eq!(fleet.energy_joules_per_verified_task_total_uj, 2_500_000);

    // 9. signet-receipt-ingest via ReceiptIngestPort
    let json_receipt = br#"{
        "kind": "foundry_saturation",
        "version": 1,
        "workload_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
        "gpu_profile_id": 1,
        "window_secs": 180,
        "achieved_gflops": 450000,
        "peak_gflops": 989000,
        "achieved_hbm_mb_s": 1400000,
        "peak_hbm_mb_s": 3350000,
        "active_vram_bytes": 50000000000,
        "total_vram_bytes": 80000000000,
        "energy_microjoules": 42000000,
        "tokens_processed": 120000,
        "verdict": "saturated"
    }"#;
    let mut sink = MemoryReceiptSink { stored: Vec::new() };
    let (summary, ack) = FabricApp::ingest_signet_receipt(json_receipt, Some(&mut sink)).unwrap();
    assert!(summary.verified);
    assert_eq!(summary.kind, "foundry_saturation");
    assert_eq!(summary.verdict, "saturated");
    assert_eq!(ack.unwrap().stored_seq, 1);
    assert_eq!(sink.stored[0].kind, ReceiptKind::FoundrySaturation);

    // 10. Port-backed fleet telemetry, drift, lineage, and columnar query
    let stub = StubTelemetryPort;
    let page = FabricApp::fetch_fleet_telemetry(
        &stub,
        &FleetTelemetryQuery {
            since_ms: Some(1_760_000_000_000),
            correlation_id: Some("w11-corr".into()),
            limit: 16,
        },
    )
    .unwrap();
    assert_eq!(page.total_matched, 1);

    let drift = FabricApp::evaluate_drift(
        &stub,
        &DriftEvaluationRequest {
            target: "foundry.achieved_tflops".into(),
            baseline_samples: vec![10.0; 6],
            current_samples: series,
            cu_ceiling: FLEET_CU_CEILING,
        },
    )
    .unwrap();
    assert!(drift.regime_shift_detected);

    let lin = FabricApp::query_lineage(
        &stub,
        &LineageQueryRequest {
            target: "fabrico11y.slice".into(),
            max_depth: 3,
        },
    )
    .unwrap();
    assert_eq!(lin.node_count, 4);

    let col = FabricApp::execute_columnar_query(
        &stub,
        &UnifiedQuerySpec {
            domain: QueryDomain::Metrics,
            since_ms: Some(1_760_000_000_000),
            where_clauses: vec!["value>100".into()],
            group_by: Vec::new(),
            agg_specs: Vec::new(),
            limit: 50,
        },
    )
    .unwrap();
    assert!(col.compiled_sql.contains("value > 100"));
}
