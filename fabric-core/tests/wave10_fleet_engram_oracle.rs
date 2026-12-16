use fabric_core::conventions::{
    ENERGY_JOULES_PER_VERIFIED_TASK, ENERGY_JOULES_PER_VERIFIED_TASK_UJ, ENGRAM_NVME_PREFETCH_US,
    ENGRAM_OVERLAP_HIDDEN_PCT, ENGRAM_PAGE_CACHE_DELTA_BYTES, FLEET_ACTIVE_SLOTS, FLEET_CU_BURNED,
    FOUNDRY_ACHIEVED_TFLOPS, FOUNDRY_HBM_BW_GBPS, FOUNDRY_VRAM_ACTIVE_BYTES, NUMERIC,
};
use fabric_core::fleet_engram::{
    EnergyMicroJoules, FLEET_CU_CEILING, FleetEngramAggregator, FleetEngramAlertKind,
    FleetEngramSample, MICROJOULES_PER_JOULE,
};
use fabric_core::{LogRecord, MetricPoint, Severity};
use std::path::Path;

#[test]
fn wave10_conventions_are_exact_and_registered_as_numeric() {
    let keys = [
        (FOUNDRY_ACHIEVED_TFLOPS, "foundry.achieved_tflops"),
        (FOUNDRY_HBM_BW_GBPS, "foundry.hbm_bw_gbps"),
        (FOUNDRY_VRAM_ACTIVE_BYTES, "foundry.vram_active_bytes"),
        (FLEET_ACTIVE_SLOTS, "fleet.active_slots"),
        (FLEET_CU_BURNED, "fleet.cu_burned"),
        (ENGRAM_OVERLAP_HIDDEN_PCT, "engram.overlap_hidden_pct"),
        (ENGRAM_NVME_PREFETCH_US, "engram.nvme_prefetch_us"),
        (
            ENGRAM_PAGE_CACHE_DELTA_BYTES,
            "engram.page_cache_delta_bytes",
        ),
        (
            ENERGY_JOULES_PER_VERIFIED_TASK,
            "energy.joules_per_verified_task",
        ),
        (
            ENERGY_JOULES_PER_VERIFIED_TASK_UJ,
            "energy.joules_per_verified_task_uj",
        ),
    ];
    for (constant, expected) in keys {
        assert_eq!(constant, expected);
        assert!(
            NUMERIC.contains(&constant),
            "{constant} must be present in conventions::NUMERIC"
        );
    }
}

#[test]
fn energy_microjoules_exact_conversion_matches_signet_bounds() {
    assert_eq!(MICROJOULES_PER_JOULE, 1_000_000);

    let e = EnergyMicroJoules::from_microjoules(1_250_000);
    assert_eq!(e.as_microjoules(), 1_250_000);
    assert!((e.as_joules_f64() - 1.25).abs() < 1e-12);

    let from_f64 = EnergyMicroJoules::from_joules_f64(1.25).expect("1.25 J");
    assert_eq!(from_f64, e);

    // Nearest microjoule rounding matches Signet's `(scaled + 0.5) as u64`.
    let rounded = EnergyMicroJoules::from_joules_f64(0.000_001_6).expect("1.6 uJ");
    assert_eq!(rounded.as_microjoules(), 2);

    // Checked arithmetic preserves exact integer microjoules.
    let sum = e
        .checked_add(EnergyMicroJoules::from_microjoules(750_000))
        .expect("add");
    assert_eq!(sum.as_microjoules(), 2_000_000);
    assert_eq!(
        sum.checked_sub(EnergyMicroJoules::from_microjoules(500_000))
            .map(EnergyMicroJoules::as_microjoules),
        Some(1_500_000)
    );
    assert_eq!(
        EnergyMicroJoules::from_microjoules(10)
            .checked_sub(EnergyMicroJoules::from_microjoules(11)),
        None
    );
    assert_eq!(
        EnergyMicroJoules::from_microjoules(u64::MAX)
            .checked_add(EnergyMicroJoules::from_microjoules(1)),
        None
    );

    // Rejects NaN, infinities, negative values, and u64::MAX overflow.
    assert!(EnergyMicroJoules::from_joules_f64(f64::NAN).is_err());
    assert!(EnergyMicroJoules::from_joules_f64(f64::INFINITY).is_err());
    assert!(EnergyMicroJoules::from_joules_f64(f64::NEG_INFINITY).is_err());
    assert!(EnergyMicroJoules::from_joules_f64(-0.001).is_err());
    assert!(EnergyMicroJoules::from_joules_f64(1e30).is_err());
}

#[test]
fn fleet_engram_aggregator_tracks_healthy_saturation_and_triggers_cu_and_page_cache_alerts() {
    assert!((FLEET_CU_CEILING - 1_000.0).abs() < f64::EPSILON);

    // 1. Healthy multi-slot Colab fleet run under 1,000 CU with 0 page-cache bounce.
    let mut healthy = FleetEngramAggregator::new();
    healthy.observe(&FleetEngramSample {
        timestamp_ms: 1_000,
        foundry_achieved_tflops: Some(620.0),
        foundry_hbm_bw_gbps: Some(2_400.0),
        foundry_vram_active_bytes: Some(58_000_000_000),
        fleet_active_slots: Some(4),
        fleet_cu_burned: Some(450.0),
        engram_overlap_hidden_pct: Some(96.0),
        engram_nvme_prefetch_us: Some(140.0),
        engram_page_cache_delta_bytes: Some(0),
        energy_joules_per_verified_task_uj: Some(2_000_000),
    });
    assert!(
        healthy.observe_log(&LogRecord {
            timestamp_ms: 2_000,
            level: "info".into(),
            source: "colab-fleet".into(),
            unit: "foundry-slot-2".into(),
            message: "step telemetry".into(),
            attributes_json: serde_json::json!({
                FOUNDRY_ACHIEVED_TFLOPS: 780.0,
                FOUNDRY_HBM_BW_GBPS: 2_800.0,
                FOUNDRY_VRAM_ACTIVE_BYTES: 64_000_000_000u64,
                FLEET_ACTIVE_SLOTS: 6u64,
                FLEET_CU_BURNED: 999.9,
                ENGRAM_OVERLAP_HIDDEN_PCT: 92.0,
                ENGRAM_NVME_PREFETCH_US: 220.0,
                ENGRAM_PAGE_CACHE_DELTA_BYTES: 0u64,
                ENERGY_JOULES_PER_VERIFIED_TASK: 4.0,
            })
            .to_string(),
        })
    );

    let sum_ok = healthy.finish();
    assert!(sum_ok.is_healthy());
    assert!(sum_ok.alerts.is_empty());
    assert!(!sum_ok.cu_ceiling_breached);
    assert!(!sum_ok.engram_page_cache_bounce_detected);
    assert_eq!(sum_ok.samples, 2);
    assert_eq!(sum_ok.max_active_slots, 6);
    assert_eq!(sum_ok.max_vram_active_bytes, 64_000_000_000);
    assert!((sum_ok.max_achieved_tflops.unwrap() - 780.0).abs() < 1e-9);
    assert!((sum_ok.mean_achieved_tflops.unwrap() - 700.0).abs() < 1e-9);
    assert!((sum_ok.mean_hbm_bw_gbps.unwrap() - 2_600.0).abs() < 1e-9);
    assert!((sum_ok.min_engram_overlap_hidden_pct.unwrap() - 92.0).abs() < 1e-9);
    assert_eq!(sum_ok.energy_verified_task_samples, 2);
    assert_eq!(sum_ok.energy_joules_per_verified_task_total_uj, 6_000_000);
    assert_eq!(
        sum_ok.energy_joules_per_verified_task_mean_uj,
        Some(3_000_000)
    );
    assert!(sum_ok.energy_joules_per_verified_task_p50.is_some());
    assert!(sum_ok.engram_nvme_prefetch_us_p95.is_some());

    // 2. Breaching 1,000 CU ceiling and triggering Engram page-cache bounce (> 0 bytes).
    let mut alerting = FleetEngramAggregator::new();
    assert!(alerting.observe_metric(&MetricPoint {
        timestamp_ms: 3_000,
        name: FLEET_CU_BURNED.into(),
        value: 1_000.0,
        host: "colab-h100-01".into(),
        slice: "foundry".into(),
        unit: "slot-0".into(),
        pid: None,
        labels_json: "{}".into(),
    }));
    assert!(alerting.observe_metric(&MetricPoint {
        timestamp_ms: 3_100,
        name: ENGRAM_PAGE_CACHE_DELTA_BYTES.into(),
        value: 4_096.0,
        host: "colab-h100-01".into(),
        slice: "foundry".into(),
        unit: "slot-0".into(),
        pid: None,
        labels_json: "{}".into(),
    }));

    let sum_bad = alerting.finish();
    assert!(!sum_bad.is_healthy());
    assert!(sum_bad.cu_ceiling_breached);
    assert!(sum_bad.engram_page_cache_bounce_detected);
    assert_eq!(sum_bad.engram_page_cache_bounce_events, 1);
    assert_eq!(sum_bad.max_engram_page_cache_delta_bytes, 4_096);
    assert_eq!(sum_bad.alerts.len(), 2);
    assert!(sum_bad.alerts.iter().any(|a| {
        a.severity == Severity::Critical
            && matches!(
                a.kind,
                FleetEngramAlertKind::CuCeilingExceeded { cu_burned, ceiling }
                    if (cu_burned - 1_000.0).abs() < 1e-9 && (ceiling - 1_000.0).abs() < 1e-9
            )
    }));
    assert!(sum_bad.alerts.iter().any(|a| {
        a.severity == Severity::Critical
            && matches!(
                a.kind,
                FleetEngramAlertKind::EngramPageCacheBounce {
                    max_delta_bytes: 4_096,
                    bounce_events: 1
                }
            )
    }));
}

#[test]
fn fleet_engram_module_is_strictly_sans_io() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let code: String = std::fs::read_to_string(manifest_dir.join("src/fleet_engram.rs"))
        .expect("read fabric-core/src/fleet_engram.rs")
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in [
        "std::fs",
        "std::net",
        "std::env",
        "std::time",
        "SystemTime",
        "chrono::",
        "tokio::",
    ] {
        assert!(
            !code.contains(forbidden),
            "fabric-core/src/fleet_engram.rs must remain strictly Sans-I/O (found {forbidden})"
        );
    }
}
