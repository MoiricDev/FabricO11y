use fabric_core::scaling::{
    AdvisorySeverity, CalculusConfig, CalculusEvent, CalculusTracker, HostEnvelope,
    ParquetCompressionProfile, ResourceBudget, RuntimeSample, ScalingIssue, ScalingMeasure,
    StorageTier, burn_rate_eta_secs, evaluate_snapshot, ratio_bps,
};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;

fn e2_micro_budget() -> ResourceBudget {
    ResourceBudget::derive(&HostEnvelope {
        cgroup_memory_limit_bytes: Some(540 * MIB),
        host_memory_total_bytes: Some(952 * MIB),
        effective_cpu_millicores: Some(2_000),
        storage_tier: StorageTier::RotationalOrStandardPd,
    })
}

fn healthy_sample() -> RuntimeSample {
    RuntimeSample {
        memory_working_set_bytes: Some(120 * MIB),
        memory_limit_bytes: Some(540 * MIB),
        memory_spendable_bytes: None,
        psi_mem_some_avg10_bps: 0,
        psi_mem_full_avg10_bps: 0,
        psi_io_some_avg10_bps: 100,
        psi_io_full_avg10_bps: 0,
        psi_cpu_some_avg10_bps: 100,
        cpu_steal_bps: None,
        open_descriptors: Some(64),
        nofile_soft_limit: Some(65_536),
        canonical_used_bytes: Some(200 * MIB),
        canonical_quota_bytes: 8 * GIB,
        projection_used_bytes: Some(100 * MIB),
        projection_quota_bytes: 6 * GIB,
        projection_manifest_bytes: Some(128 * KIB),
        projection_max_manifest_bytes: 16 * MIB,
        projection_segment_count: Some(16),
        canonical_fs_total_bytes: Some(22 * GIB),
        canonical_fs_avail_bytes: Some(18 * GIB),
        projection_fs_total_bytes: Some(22 * GIB),
        projection_fs_avail_bytes: Some(18 * GIB),
        same_backing_fs: false,
        projection_lag_rows: Some(0),
        active_connections: 2,
        connection_limit: 16,
        enrolled_origins: 3,
        storage_tier: StorageTier::RotationalOrStandardPd,
    }
}

#[test]
fn derives_budgets_across_host_profiles() {
    let micro = e2_micro_budget();
    assert_eq!(micro.effective_memory_bytes, 540 * MIB);
    assert_eq!(micro.query_pool_bytes, (135 * MIB) as usize);
    assert_eq!(micro.sqlite_cache_kib, 4_320);
    assert_eq!(
        micro.parquet_compression,
        ParquetCompressionProfile::ZstdFast
    );
    assert_eq!(micro.parquet_compression.zstd_level(), 1);
    assert_eq!(micro.parquet_row_group_rows, 2_048);
    assert_eq!(micro.projector_flush_interval_ms, 2_000);
    assert_eq!(micro.worker_threads, 4);

    let blade = ResourceBudget::derive(&HostEnvelope {
        cgroup_memory_limit_bytes: None,
        host_memory_total_bytes: Some(32 * GIB),
        effective_cpu_millicores: Some(12_000),
        storage_tier: StorageTier::SolidStateOrNvme,
    });
    assert_eq!(blade.effective_memory_bytes, 32 * GIB);
    assert_eq!(blade.query_pool_bytes, (4 * GIB) as usize);
    assert_eq!(blade.sqlite_cache_kib, 32_768);
    assert_eq!(
        blade.parquet_compression,
        ParquetCompressionProfile::ZstdBalanced
    );
    assert_eq!(blade.parquet_compression.zstd_level(), 3);
    assert_eq!(blade.parquet_row_group_rows, 8_192);
    assert_eq!(blade.projector_flush_interval_ms, 1_000);
    assert_eq!(blade.worker_threads, 16);

    let empty = ResourceBudget::derive(&HostEnvelope::default());
    assert_eq!(empty.effective_memory_bytes, GIB);
    assert_eq!(empty.effective_cpu_millicores, 2_000);
    assert_eq!(empty.query_pool_bytes, (256 * MIB) as usize);
    assert_eq!(empty.sqlite_cache_kib, 8_192);
    assert_eq!(empty.parquet_row_group_rows, 4_096);
    assert_eq!(empty.projector_flush_interval_ms, 1_000);
    assert_eq!(empty.worker_threads, 4);

    let cgroup_wins = ResourceBudget::derive(&HostEnvelope {
        cgroup_memory_limit_bytes: Some(2 * GIB),
        host_memory_total_bytes: Some(64 * GIB),
        effective_cpu_millicores: Some(1_000),
        storage_tier: StorageTier::SolidStateOrNvme,
    });
    assert_eq!(cgroup_wins.effective_memory_bytes, 2 * GIB);
    assert_eq!(cgroup_wins.query_pool_bytes, (512 * MIB) as usize);
    assert_eq!(
        cgroup_wins.parquet_compression,
        ParquetCompressionProfile::ZstdFast
    );
}

#[test]
fn healthy_steady_state_emits_zero_advisories() {
    let budget = e2_micro_budget();
    let sample = healthy_sample();
    let mut tracker = CalculusTracker::new(budget.clone(), CalculusConfig::default());
    assert!(evaluate_snapshot(&budget, None, &sample, 0).is_empty());
    assert!(tracker.observe(&sample, 0).is_empty());
    assert!(tracker.observe(&sample, 15).is_empty());
    assert!(tracker.observe(&sample, 30).is_empty());
}

#[test]
fn every_scaling_issue_maps_to_expected_measure_and_log_format() {
    let budget = e2_micro_budget();
    let cases: Vec<(RuntimeSample, ScalingIssue, ScalingMeasure)> = vec![
        (
            {
                let mut s = healthy_sample();
                s.memory_working_set_bytes = Some(410 * MIB);
                s
            },
            ScalingIssue::MemoryCeilingPressure,
            ScalingMeasure::VerticalRam,
        ),
        (
            {
                let mut s = healthy_sample();
                s.nofile_soft_limit = Some(1_000);
                s.open_descriptors = Some(700);
                s
            },
            ScalingIssue::DescriptorCeilingPressure,
            ScalingMeasure::RaiseDescriptorLimit,
        ),
        (
            {
                let mut s = healthy_sample();
                s.psi_cpu_some_avg10_bps = 2_000;
                s
            },
            ScalingIssue::CpuThrottleOrSaturation,
            ScalingMeasure::VerticalCpu,
        ),
        (
            {
                let mut s = healthy_sample();
                s.psi_io_some_avg10_bps = 1_500;
                s
            },
            ScalingIssue::StorageIoBottleneck,
            ScalingMeasure::StorageTierUpgrade,
        ),
        (
            {
                let mut s = healthy_sample();
                s.canonical_used_bytes = Some(7 * GIB);
                s
            },
            ScalingIssue::CanonicalQuotaExhaustion,
            ScalingMeasure::ExpandQuotaOrEnableRollingTtl,
        ),
        (
            {
                let mut s = healthy_sample();
                s.projection_used_bytes = Some(5 * GIB);
                s
            },
            ScalingIssue::ProjectionQuotaExhaustion,
            ScalingMeasure::ExpandQuotaOrEnableRollingTtl,
        ),
        (
            {
                let mut s = healthy_sample();
                s.projection_manifest_bytes = Some(12 * MIB);
                s
            },
            ScalingIssue::ProjectionManifestCapApproaching,
            ScalingMeasure::CompactProjectionSegments,
        ),
        (
            {
                let mut s = healthy_sample();
                s.projection_segment_count = Some(300);
                s.projection_used_bytes = Some(30 * MIB);
                s
            },
            ScalingIssue::ProjectionSmallSegmentFragmentation,
            ScalingMeasure::CompactProjectionSegments,
        ),
        (
            {
                let mut s = healthy_sample();
                s.canonical_fs_avail_bytes = Some(2 * GIB);
                s.projection_fs_avail_bytes = Some(10 * GIB);
                s
            },
            ScalingIssue::BackingVolumeLowFreeSpace,
            ScalingMeasure::ExpandBackingVolume,
        ),
        (
            {
                let mut s = healthy_sample();
                s.projection_lag_rows = Some(5_000);
                s
            },
            ScalingIssue::ProjectionBacklogLag,
            ScalingMeasure::StorageTierUpgrade,
        ),
        (
            {
                let mut s = healthy_sample();
                s.active_connections = 14;
                s
            },
            ScalingIssue::ConnectionPoolSaturation,
            ScalingMeasure::RaiseConnectionLimit,
        ),
        (
            {
                let mut s = healthy_sample();
                s.enrolled_origins = 10;
                s.psi_io_some_avg10_bps = 1_500;
                s
            },
            ScalingIssue::MultiOriginFanInPressure,
            ScalingMeasure::EdgePushdownFederation,
        ),
        (
            {
                let mut s = healthy_sample();
                s.projection_used_bytes = Some(5 * GIB);
                s.psi_cpu_some_avg10_bps = 2_000;
                s
            },
            ScalingIssue::ColdHistoryBurstCandidate,
            ScalingMeasure::StatelessBurstOffload,
        ),
    ];

    for (sample, expected_issue, expected_measure) in cases {
        let advs = evaluate_snapshot(&budget, None, &sample, 0);
        let found = advs
            .iter()
            .find(|a| a.issue == expected_issue)
            .unwrap_or_else(|| {
                panic!(
                    "expected issue {} not emitted; got {:?}",
                    expected_issue.as_str(),
                    advs.iter().map(|a| a.issue).collect::<Vec<_>>()
                )
            });
        assert_eq!(found.measure, expected_measure);
        let line = found.format_log_line();
        assert!(!line.contains('\n'));
        assert!(line.contains(&format!("issue={}", expected_issue.as_str())));
        assert!(line.contains(&format!("measure={}", expected_measure.as_str())));
        assert!(line.contains("metric="));
        assert!(line.contains("summary="));
        assert!(line.contains("recommend="));
    }

    // NVMe lag recommends VerticalCpu instead of StorageTierUpgrade.
    let mut nvme_lag = healthy_sample();
    nvme_lag.storage_tier = StorageTier::SolidStateOrNvme;
    nvme_lag.projection_lag_rows = Some(5_000);
    let advs = evaluate_snapshot(&budget, None, &nvme_lag, 0);
    let lag = advs
        .iter()
        .find(|a| a.issue == ScalingIssue::ProjectionBacklogLag)
        .unwrap();
    assert_eq!(lag.measure, ScalingMeasure::VerticalCpu);
}

#[test]
fn burn_rate_eta_and_overflow_safety() {
    assert_eq!(
        burn_rate_eta_secs(Some(10 * MIB), 11 * MIB, 111 * MIB, 10),
        Some(1_000)
    );
    assert_eq!(
        burn_rate_eta_secs(Some(10 * MIB), 10 * MIB, 20 * MIB, 10),
        None
    );
    assert_eq!(
        burn_rate_eta_secs(Some(12 * MIB), 10 * MIB, 20 * MIB, 10),
        None
    );
    assert_eq!(
        burn_rate_eta_secs(Some(10 * MIB), 11 * MIB, 20 * MIB, 0),
        None
    );
    assert_eq!(burn_rate_eta_secs(None, 11 * MIB, 20 * MIB, 10), None);
    assert_eq!(ratio_bps(100, 0), 0);
    assert_eq!(ratio_bps(u64::MAX, 1), u32::MAX);
    assert_eq!(ratio_bps(3, 4), 7_500);
}

#[test]
fn tracker_enforces_hysteresis_cooldown_escalation_and_recovery() {
    let budget = e2_micro_budget();
    let mut tracker = CalculusTracker::new(
        budget,
        CalculusConfig {
            transient_confirm_samples: 2,
            cooldown_secs: 300,
        },
    );

    // 1. Transient Warn suppressed on first breach, emitted on second.
    let mut warn = healthy_sample();
    warn.psi_cpu_some_avg10_bps = 2_000;
    assert!(tracker.observe(&warn, 0).is_empty());
    let emitted = tracker.observe(&warn, 15);
    assert_eq!(emitted.len(), 1);
    match &emitted[0] {
        CalculusEvent::Advisory(a) => {
            assert_eq!(a.issue, ScalingIssue::CpuThrottleOrSaturation);
            assert_eq!(a.severity, AdvisorySeverity::Warn);
        }
        other => panic!("expected advisory, got {other:?}"),
    }

    // 2. Cooldown suppresses repeat Warn.
    assert!(tracker.observe(&warn, 30).is_empty());

    // 3. Escalation Warn -> Critical on non-immediate issue requires confirm_needed consecutive Critical samples.
    let mut crit = warn.clone();
    crit.psi_cpu_some_avg10_bps = 4_000;
    assert!(tracker.observe(&crit, 45).is_empty());
    let esc = tracker.observe(&crit, 60);
    assert_eq!(esc.len(), 1);
    match &esc[0] {
        CalculusEvent::Advisory(a) => assert_eq!(a.severity, AdvisorySeverity::Critical),
        other => panic!("expected escalated advisory, got {other:?}"),
    }

    // 4. Recovery after 2 consecutive healthy samples.
    let healthy = healthy_sample();
    assert!(tracker.observe(&healthy, 75).is_empty());
    let rec = tracker.observe(&healthy, 90);
    assert_eq!(rec.len(), 1);
    match &rec[0] {
        CalculusEvent::Recovered { issue, .. } => {
            assert_eq!(*issue, ScalingIssue::CpuThrottleOrSaturation);
        }
        other => panic!("expected recovered event, got {other:?}"),
    }

    // 5. Immediate Critical fires in 1 sample for quota exhaustion and handles non-monotonic clock.
    let mut quota_crit = healthy_sample();
    quota_crit.canonical_used_bytes = Some(8 * GIB - MIB);
    let immediate = tracker.observe(&quota_crit, 50);
    assert!(immediate.iter().any(|e| matches!(
        e,
        CalculusEvent::Advisory(a)
            if a.issue == ScalingIssue::CanonicalQuotaExhaustion
                && a.severity == AdvisorySeverity::Critical
    )));
}

#[test]
fn psi_fallback_uses_consistent_ceiling_steal_attribution_and_same_fs_sum() {
    let budget = e2_micro_budget();

    // PSI memory fallback uses 10_000 ceiling matching util_bps scale.
    let mut mem_psi = healthy_sample();
    mem_psi.memory_working_set_bytes = None;
    mem_psi.memory_limit_bytes = None;
    mem_psi.psi_mem_full_avg10_bps = 250;
    let advs = evaluate_snapshot(&budget, None, &mem_psi, 0);
    let mem = advs
        .iter()
        .find(|a| a.issue == ScalingIssue::MemoryCeilingPressure)
        .unwrap();
    assert_eq!(mem.ceiling, 10_000);
    assert_eq!(mem.measured, 250);
    assert_eq!(mem.utilization_bps, 250);

    // Hypervisor CPU steal attributes contention instead of blindly blaming cgroup quota.
    let mut steal = healthy_sample();
    steal.psi_cpu_some_avg10_bps = 2_000;
    steal.cpu_steal_bps = Some(1_500);
    let advs = evaluate_snapshot(&budget, None, &steal, 0);
    let cpu = advs
        .iter()
        .find(|a| a.issue == ScalingIssue::CpuThrottleOrSaturation)
        .unwrap();
    assert!(cpu.summary.contains("steal_bps=1500"));
    assert!(cpu.recommendation.contains("hypervisor CPU steal"));

    // Shared backing FS sums remaining canonical + projection quotas.
    let mut shared = healthy_sample();
    shared.same_backing_fs = true;
    shared.canonical_fs_total_bytes = Some(22 * GIB);
    shared.canonical_fs_avail_bytes = Some(10 * GIB);
    shared.projection_fs_total_bytes = Some(22 * GIB);
    shared.projection_fs_avail_bytes = Some(10 * GIB);
    // canonical remaining ~7.8 GiB + projection remaining ~5.9 GiB = ~13.7 GiB > 10 GiB avail.
    let advs = evaluate_snapshot(&budget, None, &shared, 0);
    let fs_adv = advs
        .iter()
        .find(|a| a.issue == ScalingIssue::BackingVolumeLowFreeSpace)
        .unwrap();
    assert_eq!(fs_adv.metric_name, "shared_fs_avail_bytes");

    // Separate backing volumes do NOT sum across devices.
    shared.same_backing_fs = false;
    assert!(
        evaluate_snapshot(&budget, None, &shared, 0)
            .iter()
            .all(|a| a.issue != ScalingIssue::BackingVolumeLowFreeSpace)
    );
}

#[test]
fn log_formatting_sanitizes_control_and_token_characters() {
    let mut adv = evaluate_snapshot(
        &e2_micro_budget(),
        None,
        &{
            let mut s = healthy_sample();
            s.psi_cpu_some_avg10_bps = 2_000;
            s
        },
        0,
    )
    .pop()
    .unwrap();
    adv.metric_name = "bad metric\x1b[31m=\"x\"".into();
    adv.summary = "evil\x1b]0;pwn\x07\n\"quote\"".into();
    let line = adv.format_log_line();
    assert!(!line.chars().any(|c| c.is_control()));
    assert!(line.contains("metric=bad_metric__31m__x_"));
    assert!(line.contains("\\x1b]0;pwn\\x07\\n'quote'"));
}
