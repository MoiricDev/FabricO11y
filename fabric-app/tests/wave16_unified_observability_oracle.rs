#![forbid(unsafe_code)]
//! Wave 16 Room-1 frozen black-box verifier oracle for `unified-observability-tui` (`W16-4`).

use fabric_app::{
    Aggregation, AlertSeverity, CANONICAL_SIGNALS, CardinalityGuard, ChangeAnnotation,
    ChangeAnnotationBus, ChangeCategory, DashboardSpec, FabricApp, PanelSpec, Perspective,
    SignalKind, Tier, WATCHDOG_HEARTBEAT_INTERVAL_S, WATCHDOG_PAGE_TIMEOUT_S, WatchdogState,
    canonical_tier0_dashboard, canonical_tier1_dashboards,
};
use std::collections::BTreeMap;

fn valid_annotation(ts: &str, ref_id: &str) -> ChangeAnnotation {
    ChangeAnnotation {
        event_id: "01941234-5678-7abc-8def-0123456789ab".to_string(),
        timestamp_utc: ts.to_string(),
        timestamp_unix_s: 1_797_528_000,
        category: ChangeCategory::Deploy,
        env: "prod".to_string(),
        service: "inference-gateway".to_string(),
        actor: "release-bot".to_string(),
        artifact_ref: ref_id.to_string(),
        summary: "Roll out quantized router weights".to_string(),
    }
}

#[test]
fn capability_catalog_replaces_edge_hud_with_unified_observability_tui() {
    let caps = FabricApp::capabilities();
    assert_eq!(caps.len(), 15, "expected 15 active FabricO11y capabilities");
    assert!(
        caps.iter().all(|c| c.id != "edge-hud-session-projector"),
        "legacy edge-hud-session-projector must be completely erased"
    );
    let entry = caps
        .iter()
        .find(|c| c.id == "unified-observability-tui")
        .expect("missing unified-observability-tui capability");
    assert_eq!(
        entry.owner,
        "fabric-core::observability::validate_dashboard_spec"
    );
    assert_eq!(entry.layer, "core");
    assert_eq!(
        entry.api_surface,
        "fabric_app::FabricApp::validate_dashboard_spec"
    );
    assert_eq!(entry.cli_command, "fabric tui");
}

#[test]
fn canonical_signal_registry_covers_all_23_perspective_and_cross_cutting_signals() {
    let required = [
        "slo.burn_rate",
        "service.error_ratio",
        "service.latency_p99_us",
        "service.request_rate_rps",
        "ai.ttft_p99_us",
        "ai.tpot_p99_us",
        "ai.tool_schema_error_bps",
        "ai.semantic_eval_lag_s",
        "ai.token_throughput_tps",
        "platform.queue_depth_max",
        "platform.quota_utilization_max_bps",
        "platform.scheduler_wait_p99_us",
        "platform.consumer_lag_max",
        "infra.cpu_psi_max_bps",
        "infra.mem_psi_max_bps",
        "infra.gpu_util_heatmap",
        "infra.io_saturation_max_bps",
        "infra.vram_free_min_mib",
        "o11y.ingest_drop_bps",
        "o11y.pipeline_lag_p99_us",
        "o11y.watchdog_heartbeat_age_s",
        "o11y.cardinality_reject_count",
        "o11y.wal_backpressure_max_bps",
        "state.replication_lag_max_ms",
        "sec.auth_failure_rate",
        "finops.burn_nusd_per_hr",
    ];
    for name in required {
        assert!(
            CANONICAL_SIGNALS.iter().any(|s| s.name == name),
            "missing canonical signal {name}"
        );
    }
    assert!(CANONICAL_SIGNALS.len() >= 26);
}

#[test]
fn invariant_1_2_3_4_dashboard_schema_and_canonical_dashboards() {
    let t0 = canonical_tier0_dashboard();
    assert_eq!(t0.tier, Tier::Tier0);
    assert_eq!(t0.panels.len(), 15, "Tier 0 must have exact 5x3=15 panels");
    assert!(t0.annotations_enabled);
    FabricApp::validate_dashboard_spec(&t0).expect("canonical T0 valid");

    let t1s = canonical_tier1_dashboards();
    assert_eq!(t1s.len(), 5);
    for d in &t1s {
        FabricApp::validate_dashboard_spec(d).expect("canonical T1 valid");
    }

    // Invariant 1: > 15 panels rejected
    let mut too_many = t0.clone();
    too_many.panels.push(t0.panels[0].clone());
    assert_eq!(
        FabricApp::validate_dashboard_spec(&too_many)
            .unwrap_err()
            .code(),
        "obs-panel-budget-exceeded"
    );

    // Invariant 2: latency panel without exemplar trace_id rejected
    let mut bad_latency = t0.clone();
    bad_latency.panels[2].exemplar_field = None;
    assert_eq!(
        FabricApp::validate_dashboard_spec(&bad_latency)
            .unwrap_err()
            .code(),
        "obs-latency-exemplar-required"
    );

    // Invariant 3: Tier 0 saturation panel using p50/sum/min rejected
    let mut bad_sat = t0.clone();
    let sat_idx = bad_sat
        .panels
        .iter()
        .position(|p| p.signal_kind == SignalKind::Saturation)
        .expect("saturation panel");
    bad_sat.panels[sat_idx].aggregation = Aggregation::P50;
    assert_eq!(
        FabricApp::validate_dashboard_spec(&bad_sat)
            .unwrap_err()
            .code(),
        "obs-saturation-average-forbidden"
    );

    // Invariant 4: annotations_enabled == false rejected
    let mut no_ann = t0.clone();
    no_ann.annotations_enabled = false;
    assert_eq!(
        FabricApp::validate_dashboard_spec(&no_ann)
            .unwrap_err()
            .code(),
        "obs-annotations-disabled"
    );

    // Schema bounds: bad id, refresh_interval_s out of 5..=300, title > 48
    let mut bad_id = t0.clone();
    bad_id.id = "T9_INVALID".to_string();
    assert_eq!(
        FabricApp::validate_dashboard_spec(&bad_id)
            .unwrap_err()
            .code(),
        "obs-invalid-dashboard-id"
    );
    let mut bad_refresh = t0.clone();
    bad_refresh.refresh_interval_s = 4;
    assert_eq!(
        FabricApp::validate_dashboard_spec(&bad_refresh)
            .unwrap_err()
            .code(),
        "obs-invalid-refresh-interval"
    );
    let mut bad_title = DashboardSpec {
        id: "t0-custom".to_string(),
        tier: Tier::Tier0,
        refresh_interval_s: 15,
        annotations_enabled: true,
        panels: vec![PanelSpec {
            id: "p1".to_string(),
            title: "A".repeat(49),
            perspective: Perspective::Reliability,
            signal: "slo.burn_rate".to_string(),
            signal_kind: SignalKind::BurnRate,
            aggregation: Aggregation::Max,
            exemplar_field: None,
        }],
    };
    assert_eq!(
        FabricApp::validate_dashboard_spec(&bad_title)
            .unwrap_err()
            .code(),
        "obs-panel-title-too-long"
    );
    bad_title.panels[0].title = "Valid Title".to_string();
    FabricApp::validate_dashboard_spec(&bad_title).expect("valid custom T0");
}

#[test]
fn dashboard_json_decoder_rejects_mean_avg_and_hostile_json() {
    let mean_json = br#"{"id":"t0-bad","tier":0,"refresh_interval_s":15,"annotations_enabled":true,"panels":[{"id":"p1","title":"Lat","perspective":"reliability","signal":"service.latency_p99_us","signal_kind":"latency_histogram","aggregation":"mean","exemplar_field":"trace_id"}]}"#;
    assert_eq!(
        FabricApp::validate_dashboard_spec_json(mean_json)
            .unwrap_err()
            .code(),
        "obs-mean-latency-forbidden"
    );

    let avg_json = br#"{"id":"t1-bad","tier":1,"refresh_interval_s":15,"annotations_enabled":true,"panels":[{"id":"p1","title":"Lat","perspective":"reliability","signal":"service.latency_p99_us","signal_kind":"latency_histogram","aggregation":"avg","exemplar_field":"trace_id"}]}"#;
    assert_eq!(
        FabricApp::validate_dashboard_spec_json(avg_json)
            .unwrap_err()
            .code(),
        "obs-mean-latency-forbidden"
    );

    let dup_key = br#"{"id":"t0-a","id":"t0-b","tier":0,"refresh_interval_s":15,"annotations_enabled":true,"panels":[]}"#;
    assert!(FabricApp::validate_dashboard_spec_json(dup_key).is_err());

    let float_tier = br#"{"id":"t0-a","tier":0.0,"refresh_interval_s":15,"annotations_enabled":true,"panels":[]}"#;
    assert!(FabricApp::validate_dashboard_spec_json(float_tier).is_err());
}

#[test]
fn invariant_4_change_annotation_bus_validates_and_synchronizes() {
    let mut bus = ChangeAnnotationBus::new();
    let ann = valid_annotation("2026-12-17T17:40:00Z", "sha:abc1234");
    bus.publish(ann.clone()).expect("valid annotation");
    let hits = bus.query(1_797_527_000, 1_797_529_000, Some("prod"), None);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].artifact_ref, "sha:abc1234");

    // Bad UUID-v7 (version 4 instead of 7)
    let mut bad_uuid = ann.clone();
    bad_uuid.event_id = "01941234-5678-4abc-8def-0123456789ab".to_string();
    assert_eq!(
        bus.publish(bad_uuid).unwrap_err().code(),
        "obs-invalid-uuidv7"
    );

    // Bad timestamp (not UTC Z)
    let mut bad_ts = ann.clone();
    bad_ts.timestamp_utc = "2026-12-17T17:40:00+02:00".to_string();
    assert_eq!(
        bus.publish(bad_ts).unwrap_err().code(),
        "obs-invalid-utc-timestamp"
    );

    // Summary > 120 chars
    let mut bad_sum = ann;
    bad_sum.summary = "x".repeat(121);
    assert_eq!(
        bus.publish(bad_sum).unwrap_err().code(),
        "obs-annotation-summary-too-long"
    );
}

#[test]
fn invariant_5_cardinality_boundary_enforces_allowlist_and_caps() {
    let mut guard = CardinalityGuard::new();
    let mut ok = BTreeMap::new();
    ok.insert("env".to_string(), "prod".to_string());
    ok.insert("service".to_string(), "gateway".to_string());
    ok.insert("region".to_string(), "us-central1".to_string());
    ok.insert("perspective".to_string(), "ai-ml".to_string());
    ok.insert("model_id".to_string(), "qwen-4b".to_string());
    ok.insert("prompt_version".to_string(), "v1".to_string());
    guard
        .validate_tsdb_labels(&ok)
        .expect("allowed labels pass");

    // All 11 unconditionally forbidden attributes rejected
    for forbidden in [
        "trace_id",
        "span_id",
        "request_id",
        "session_id",
        "user_id",
        "host_ip",
        "pod_uid",
        "container_id",
        "prompt_hash",
        "tool_args",
        "raw_error_message",
    ] {
        let mut bad = ok.clone();
        bad.insert(forbidden.to_string(), "unbounded-val".to_string());
        let err = guard.validate_tsdb_labels(&bad).unwrap_err();
        assert_eq!(err.code(), "obs-forbidden-cardinality-attribute");
    }

    // prompt_version cap = 20 active
    for i in 2..=20 {
        let mut m = ok.clone();
        m.insert("prompt_version".to_string(), format!("v{i}"));
        guard.validate_tsdb_labels(&m).expect("within 20 active");
    }
    let mut pv21 = ok.clone();
    pv21.insert("prompt_version".to_string(), "v21".to_string());
    assert_eq!(
        guard.validate_tsdb_labels(&pv21).unwrap_err().code(),
        "obs-prompt-version-cap-exceeded"
    );

    // tenant_id allowed when < 50 active, rejected at 50th
    for i in 1..50 {
        let mut m = ok.clone();
        m.insert("tenant_id".to_string(), format!("t-{i}"));
        guard.validate_tsdb_labels(&m).expect("within 49 tenants");
    }
    let mut t50 = ok;
    t50.insert("tenant_id".to_string(), "t-50".to_string());
    assert_eq!(
        guard.validate_tsdb_labels(&t50).unwrap_err().code(),
        "obs-tenant-cardinality-exceeded"
    );
}

#[test]
fn invariant_6_watchdog_and_multi_window_slo_and_ai_alerting() {
    assert_eq!(WATCHDOG_HEARTBEAT_INTERVAL_S, 60);
    assert_eq!(WATCHDOG_PAGE_TIMEOUT_S, 180);

    let healthy = FabricApp::evaluate_watchdog_liveness(Some(1000), 1060, 0);
    assert_eq!(healthy.state, WatchdogState::Healthy);
    assert!(!healthy.should_page);

    let degraded = FabricApp::evaluate_watchdog_liveness(Some(1000), 1179, 2000);
    assert_eq!(degraded.state, WatchdogState::Degraded);
    assert!(!degraded.should_page);

    let paged = FabricApp::evaluate_watchdog_liveness(Some(1000), 1180, 10_000);
    assert_eq!(paged.state, WatchdogState::OutOfBandPage);
    assert!(paged.should_page);
    assert_eq!(paged.silence_s, 180);

    // SLO Multi-Window Burn: 1h > 14.4 && 5m > 14.4 -> Page; 24h > 3.0 && 2h > 3.0 -> Ticket
    assert_eq!(
        FabricApp::evaluate_slo_burn(14_401, 14_401, 1_000, 1_000),
        AlertSeverity::Page
    );
    assert_eq!(
        FabricApp::evaluate_slo_burn(14_400, 14_400, 3_000, 3_000),
        AlertSeverity::Ok
    );
    assert_eq!(
        FabricApp::evaluate_slo_burn(5_000, 5_000, 3_001, 3_001),
        AlertSeverity::Ticket
    );

    // AI fast proxy (5m-15m Page) vs async eval (1h-6h Ticket)
    let ai_page = FabricApp::evaluate_ai_alerts(300, 500, 30_000, 3600, 100);
    assert_eq!(ai_page.fast_proxy_severity, AlertSeverity::Page);
    assert_eq!(ai_page.async_eval_severity, AlertSeverity::Ok);

    let ai_ticket = FabricApp::evaluate_ai_alerts(300, 10, 11_000, 21_600, 1_200);
    assert_eq!(ai_ticket.fast_proxy_severity, AlertSeverity::Ok);
    assert_eq!(ai_ticket.async_eval_severity, AlertSeverity::Ticket);
}
