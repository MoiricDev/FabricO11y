use fabric_app::{
    AblationError, AblationRecord, FabricApp, InterferenceClass, InterferenceMetric,
    MetricPolarity, PostVonNeumannPattern,
};

fn base_record(rung_id: u8, active_patterns: Vec<PostVonNeumannPattern>) -> AblationRecord {
    AblationRecord {
        rung_id,
        active_patterns,
        llc_load_misses: 10_000,
        l1_icache_load_misses: 2_000,
        cu_launch_count: 1_000,
        io_uring_overlap_bps: 4_000,
        treewy_zero_copy_rollbacks: 100,
        raw_tok_s: 120.0,
        effective_tok_s: 100.0,
        mj_per_verified_task: 50.0,
        gpu_nvml_uj_per_task: None,
        cpu_rapl_uj_per_task: None,
    }
}

fn canonical_four_rung_suite() -> Vec<AblationRecord> {
    use PostVonNeumannPattern::{Cows, Hww, Lar, Lsf, Sdd};
    vec![
        // Rung 0: baseline M_0
        base_record(0, vec![]),
        // Rung 1: solo runs
        AblationRecord {
            llc_load_misses: 8_000,
            l1_icache_load_misses: 1_900,
            cu_launch_count: 800,
            io_uring_overlap_bps: 5_000,
            treewy_zero_copy_rollbacks: 90,
            raw_tok_s: 140.0,
            effective_tok_s: 120.0,
            mj_per_verified_task: 45.0,
            ..base_record(1, vec![Sdd])
        },
        AblationRecord {
            llc_load_misses: 8_500,
            l1_icache_load_misses: 1_950,
            cu_launch_count: 950,
            io_uring_overlap_bps: 5_500,
            treewy_zero_copy_rollbacks: 95,
            raw_tok_s: 135.0,
            effective_tok_s: 115.0,
            mj_per_verified_task: 46.0,
            ..base_record(1, vec![Lsf])
        },
        AblationRecord {
            llc_load_misses: 9_500,
            l1_icache_load_misses: 2_500,
            cu_launch_count: 900,
            io_uring_overlap_bps: 4_200,
            treewy_zero_copy_rollbacks: 98,
            raw_tok_s: 130.0,
            effective_tok_s: 110.0,
            mj_per_verified_task: 48.0,
            ..base_record(1, vec![Hww])
        },
        AblationRecord {
            llc_load_misses: 9_200,
            l1_icache_load_misses: 2_100,
            cu_launch_count: 920,
            io_uring_overlap_bps: 4_800,
            treewy_zero_copy_rollbacks: 92,
            raw_tok_s: 132.0,
            effective_tok_s: 112.0,
            mj_per_verified_task: 47.0,
            ..base_record(1, vec![Lar])
        },
        // Rung 2: (SDD, LSF) -> strictly constructive across throughput, energy, LLC, overlap
        AblationRecord {
            llc_load_misses: 5_500, // delta = 5500 - 8000 - 8500 + 10000 = -1000 (constructive)
            l1_icache_load_misses: 1_800, // delta = -50 (constructive)
            cu_launch_count: 700,   // delta = -50 (constructive)
            io_uring_overlap_bps: 7_500, // delta = +1000 (constructive)
            treewy_zero_copy_rollbacks: 80, // delta = -5 (constructive)
            raw_tok_s: 170.0,       // delta = +15.0 (constructive)
            effective_tok_s: 150.0, // delta = +15.0 (constructive)
            mj_per_verified_task: 36.0, // delta = -5.0 (constructive)
            ..base_record(2, vec![Lsf, Sdd])
        },
        // Rung 2: (SDD, HWW) -> strictly additive (Delta_AB == 0 on every metric)
        AblationRecord {
            llc_load_misses: 7_500,
            l1_icache_load_misses: 2_400,
            cu_launch_count: 700,
            io_uring_overlap_bps: 5_200,
            treewy_zero_copy_rollbacks: 88,
            raw_tok_s: 150.0,
            effective_tok_s: 130.0,
            mj_per_verified_task: 43.0,
            ..base_record(2, vec![Sdd, Hww])
        },
        // Rung 2: (HWW, LAR) -> strictly destructive across throughput, I-cache, energy
        AblationRecord {
            llc_load_misses: 9_700,          // delta = +1000 (destructive)
            l1_icache_load_misses: 3_600,    // delta = +1000 (destructive)
            cu_launch_count: 920,            // delta = +100 (destructive)
            io_uring_overlap_bps: 4_500,     // delta = -500 (destructive)
            treewy_zero_copy_rollbacks: 100, // delta = +10 (destructive)
            raw_tok_s: 122.0,                // delta = -20.0 (destructive)
            effective_tok_s: 102.0,          // delta = -20.0 (destructive)
            mj_per_verified_task: 55.0,      // delta = +10.0 (destructive)
            ..base_record(2, vec![Lar, Hww])
        },
        // Rung 3: higher-order 4-pattern composition (validated and counted)
        AblationRecord {
            llc_load_misses: 4_200,
            l1_icache_load_misses: 1_750,
            cu_launch_count: 600,
            io_uring_overlap_bps: 8_400,
            treewy_zero_copy_rollbacks: 65,
            raw_tok_s: 195.0,
            effective_tok_s: 175.0,
            mj_per_verified_task: 31.5,
            ..base_record(3, vec![Lar, Cows, Lsf, Sdd])
        },
    ]
}

#[test]
fn fabric_app_registers_ablation_interference_capability_with_15_entries() {
    let caps = FabricApp::capabilities();
    assert_eq!(caps.len(), 15, "expected 15 active FabricO11y capabilities");
    let entry = caps
        .iter()
        .find(|c| c.id == "ablation-interference-analyzer")
        .expect("missing ablation-interference-analyzer capability");
    assert_eq!(
        entry.owner,
        "fabric-core::ablation::analyze_pairwise_interference"
    );
    assert_eq!(entry.layer, "core");
    assert_eq!(entry.status, "active");
    assert_eq!(
        entry.api_surface,
        "fabric_app::FabricApp::analyze_interference"
    );
    assert_eq!(
        entry.cli_command,
        "fabric analyze-interference / fabric ingest-ablation"
    );
}

#[test]
fn ingest_ablation_normalizes_all_six_patterns_and_exact_micro_units() {
    use PostVonNeumannPattern::{Cows, Hww, Lar, Lsf, Rcl, Sdd};
    let rec_a = AblationRecord {
        llc_load_misses: 12_345,
        l1_icache_load_misses: 678,
        cu_launch_count: 42,
        io_uring_overlap_bps: 8_250,
        treewy_zero_copy_rollbacks: 7,
        raw_tok_s: 125.5,
        effective_tok_s: 100.4,
        mj_per_verified_task: 42.25,
        ..base_record(3, vec![Lar, Sdd, Cows, Hww, Rcl, Lsf])
    };
    let rec_b = AblationRecord {
        active_patterns: vec![Sdd, Lsf, Rcl, Hww, Cows, Lar],
        ..rec_a.clone()
    };

    let norm_a = FabricApp::ingest_ablation(&rec_a).expect("valid ablation record");
    let norm_b = FabricApp::ingest_ablation(&rec_b).expect("valid ablation record");
    assert_eq!(norm_a.active_patterns, vec![Sdd, Lsf, Rcl, Hww, Cows, Lar]);
    assert_eq!(norm_a.raw_tok_s_micro, 125_500_000);
    assert_eq!(norm_a.effective_tok_s_micro, 100_400_000);
    assert_eq!(norm_a.mj_per_verified_task_micro, 42_250_000);
    assert_eq!(norm_a.verification_yield_bps, 8_000);
    assert_eq!(norm_a.record_sha256.len(), 64);
    assert_eq!(norm_a, norm_b, "pattern order must normalize identically");
}

#[test]
fn pairwise_interference_exact_interaction_term_and_classification() {
    use PostVonNeumannPattern::{Hww, Lar, Lsf, Sdd};
    let suite = canonical_four_rung_suite();
    let matrix = FabricApp::analyze_interference(&suite, 0).expect("valid interference matrix");

    assert_eq!(matrix.additive_band_bps, 0);
    assert_eq!(matrix.baseline_rung_id, 0);
    assert_eq!(matrix.total_records, 9);
    assert_eq!(matrix.solo_record_count, 4);
    assert_eq!(matrix.pairwise_record_count, 3);
    assert_eq!(matrix.higher_order_record_count, 1);
    assert_eq!(matrix.constructive_pairs, 1);
    assert_eq!(matrix.destructive_pairs, 1);
    assert_eq!(matrix.additive_pairs, 1);
    assert_eq!(matrix.pairs.len(), 3);
    assert_eq!(matrix.matrix_sha256.len(), 64);

    // Deterministic pair order: (SDD, LSF), (SDD, HWW), (HWW, LAR)
    let p_constructive = &matrix.pairs[0];
    assert_eq!(p_constructive.pattern_a, Sdd);
    assert_eq!(p_constructive.pattern_b, Lsf);
    assert_eq!(
        p_constructive.overall_classification,
        InterferenceClass::Constructive
    );
    assert_eq!(p_constructive.constructive_metrics, 8);
    assert_eq!(p_constructive.destructive_metrics, 0);
    assert_eq!(p_constructive.additive_metrics, 0);

    let eff = p_constructive
        .metrics
        .iter()
        .find(|m| m.metric == InterferenceMetric::EffectiveTokS)
        .expect("effective_tok_s metric");
    assert_eq!(eff.polarity, MetricPolarity::HigherIsBetter);
    assert_eq!(eff.baseline, 100_000_000);
    assert_eq!(eff.solo_a, 120_000_000);
    assert_eq!(eff.solo_b, 115_000_000);
    assert_eq!(eff.combined, 150_000_000);
    assert_eq!(eff.delta, 15_000_000);
    assert_eq!(eff.delta_bps, Some(1_500));
    assert_eq!(eff.classification, InterferenceClass::Constructive);

    let energy = p_constructive
        .metrics
        .iter()
        .find(|m| m.metric == InterferenceMetric::MjPerVerifiedTask)
        .expect("mj_per_verified_task metric");
    assert_eq!(energy.polarity, MetricPolarity::LowerIsBetter);
    assert_eq!(energy.delta, -5_000_000);
    assert_eq!(energy.delta_bps, Some(-1_000));
    assert_eq!(energy.classification, InterferenceClass::Constructive);

    let llc = p_constructive
        .metrics
        .iter()
        .find(|m| m.metric == InterferenceMetric::LlcLoadMisses)
        .expect("llc_load_misses metric");
    assert_eq!(llc.polarity, MetricPolarity::LowerIsBetter);
    assert_eq!(llc.delta, -1_000);
    assert_eq!(llc.delta_bps, Some(-1_000));
    assert_eq!(llc.classification, InterferenceClass::Constructive);

    let overlap = p_constructive
        .metrics
        .iter()
        .find(|m| m.metric == InterferenceMetric::IoUringOverlapBps)
        .expect("io_uring_overlap_bps metric");
    assert_eq!(overlap.polarity, MetricPolarity::HigherIsBetter);
    assert_eq!(overlap.delta, 1_000);
    assert_eq!(overlap.delta_bps, Some(2_500));
    assert_eq!(overlap.classification, InterferenceClass::Constructive);

    // Additive pair: (SDD, HWW)
    let p_additive = &matrix.pairs[1];
    assert_eq!(p_additive.pattern_a, Sdd);
    assert_eq!(p_additive.pattern_b, Hww);
    assert_eq!(
        p_additive.overall_classification,
        InterferenceClass::Additive
    );
    assert_eq!(p_additive.additive_metrics, 8);
    for m in &p_additive.metrics {
        assert_eq!(m.delta, 0);
        assert_eq!(m.delta_bps, Some(0));
        assert_eq!(m.classification, InterferenceClass::Additive);
    }

    // Destructive pair: (HWW, LAR)
    let p_destructive = &matrix.pairs[2];
    assert_eq!(p_destructive.pattern_a, Hww);
    assert_eq!(p_destructive.pattern_b, Lar);
    assert_eq!(
        p_destructive.overall_classification,
        InterferenceClass::Destructive
    );
    assert_eq!(p_destructive.destructive_metrics, 8);

    let icache = p_destructive
        .metrics
        .iter()
        .find(|m| m.metric == InterferenceMetric::L1IcacheLoadMisses)
        .expect("l1_icache_load_misses metric");
    assert_eq!(icache.delta, 1_000);
    assert_eq!(icache.delta_bps, Some(5_000));
    assert_eq!(icache.classification, InterferenceClass::Destructive);

    let eff_d = p_destructive
        .metrics
        .iter()
        .find(|m| m.metric == InterferenceMetric::EffectiveTokS)
        .expect("effective_tok_s metric");
    assert_eq!(eff_d.delta, -20_000_000);
    assert_eq!(eff_d.delta_bps, Some(-2_000));
    assert_eq!(eff_d.classification, InterferenceClass::Destructive);
}

#[test]
fn pairwise_interference_is_order_invariant_and_deterministic() {
    let suite = canonical_four_rung_suite();
    let mut reversed = suite.clone();
    reversed.reverse();
    for rec in &mut reversed {
        rec.active_patterns.reverse();
    }

    let m1 = FabricApp::analyze_interference(&suite, 0).expect("matrix 1");
    let m2 = FabricApp::analyze_interference(&reversed, 0).expect("matrix 2");
    assert_eq!(m1, m2);
    assert_eq!(m1.matrix_sha256, m2.matrix_sha256);
}

#[test]
fn additive_deadband_classifies_small_noise_as_additive() {
    use PostVonNeumannPattern::{Lsf, Sdd};
    let records = vec![
        AblationRecord {
            raw_tok_s: 100.0,
            effective_tok_s: 100.0,
            ..base_record(0, vec![])
        },
        AblationRecord {
            raw_tok_s: 110.0,
            effective_tok_s: 110.0,
            ..base_record(1, vec![Sdd])
        },
        AblationRecord {
            raw_tok_s: 110.0,
            effective_tok_s: 110.0,
            ..base_record(1, vec![Lsf])
        },
        // +0.50 tok/s over additive 120.0 -> +50 bps relative to M_0 = 100.0
        AblationRecord {
            raw_tok_s: 120.5,
            effective_tok_s: 120.5,
            ..base_record(2, vec![Sdd, Lsf])
        },
    ];

    let exact = FabricApp::analyze_interference(&records, 0).expect("exact");
    assert_eq!(
        exact.pairs[0].overall_classification,
        InterferenceClass::Constructive
    );

    let banded = FabricApp::analyze_interference(&records, 100).expect("100 bps band");
    assert_eq!(
        banded.pairs[0].overall_classification,
        InterferenceClass::Additive
    );
}

#[test]
fn domain_bounds_and_hostile_arithmetic_overflow_are_rejected_without_panic() {
    use PostVonNeumannPattern::{Lsf, Sdd};

    let bad_rung = base_record(4, vec![]);
    assert!(matches!(
        FabricApp::ingest_ablation(&bad_rung),
        Err(AblationError::DomainBound { .. })
    ));

    let dup_pattern = base_record(1, vec![Sdd, Sdd]);
    assert!(matches!(
        FabricApp::ingest_ablation(&dup_pattern),
        Err(AblationError::DomainBound { .. })
    ));

    let bad_overlap = AblationRecord {
        io_uring_overlap_bps: 10_001,
        ..base_record(0, vec![])
    };
    assert!(matches!(
        FabricApp::ingest_ablation(&bad_overlap),
        Err(AblationError::DomainBound { .. })
    ));

    let bad_yield = AblationRecord {
        raw_tok_s: 100.0,
        effective_tok_s: 101.0,
        ..base_record(0, vec![])
    };
    assert!(matches!(
        FabricApp::ingest_ablation(&bad_yield),
        Err(AblationError::DomainBound { .. })
    ));

    let nan_tok = AblationRecord {
        raw_tok_s: f64::NAN,
        effective_tok_s: 0.0,
        ..base_record(0, vec![])
    };
    assert!(matches!(
        FabricApp::ingest_ablation(&nan_tok),
        Err(AblationError::DomainBound { .. })
    ));

    let neg_energy = AblationRecord {
        mj_per_verified_task: -0.5,
        ..base_record(0, vec![])
    };
    assert!(matches!(
        FabricApp::ingest_ablation(&neg_energy),
        Err(AblationError::DomainBound {
            code: "negative_metric",
            ..
        })
    ));

    // IEEE-754 negative zero (-0.0) must be rejected; +0.0 remains valid
    let neg_zero = AblationRecord {
        raw_tok_s: -0.0,
        effective_tok_s: 0.0,
        mj_per_verified_task: 0.0,
        ..base_record(0, vec![])
    };
    assert!(matches!(
        FabricApp::ingest_ablation(&neg_zero),
        Err(AblationError::DomainBound {
            code: "negative_metric",
            ..
        })
    ));
    let pos_zero = AblationRecord {
        raw_tok_s: 0.0,
        effective_tok_s: 0.0,
        mj_per_verified_task: 0.0,
        ..base_record(0, vec![])
    };
    assert!(FabricApp::ingest_ablation(&pos_zero).is_ok());

    // Inverted 4-rung baseline/pattern invariants: rung 0 requires [], rungs 1..=3 require non-empty
    let baseline_with_pattern = base_record(0, vec![Sdd]);
    assert!(matches!(
        FabricApp::ingest_ablation(&baseline_with_pattern),
        Err(AblationError::DomainBound {
            code: "rung_pattern_mismatch",
            ..
        })
    ));
    let nonzero_rung_without_pattern = base_record(3, vec![]);
    assert!(matches!(
        FabricApp::ingest_ablation(&nonzero_rung_without_pattern),
        Err(AblationError::DomainBound {
            code: "rung_pattern_mismatch",
            ..
        })
    ));

    let hostile_overflow = AblationRecord {
        llc_load_misses: u64::MAX,
        ..base_record(0, vec![])
    };
    assert!(matches!(
        FabricApp::ingest_ablation(&hostile_overflow),
        Err(AblationError::ArithmeticOverflow { .. })
    ));

    // Missing baseline
    let no_baseline = vec![
        base_record(1, vec![Sdd]),
        base_record(1, vec![Lsf]),
        base_record(2, vec![Sdd, Lsf]),
    ];
    assert!(matches!(
        FabricApp::analyze_interference(&no_baseline, 0),
        Err(AblationError::DomainBound { .. })
    ));

    // Missing solo run for pair
    let missing_solo = vec![
        base_record(0, vec![]),
        base_record(1, vec![Sdd]),
        base_record(2, vec![Sdd, Lsf]),
    ];
    assert!(matches!(
        FabricApp::analyze_interference(&missing_solo, 0),
        Err(AblationError::DomainBound { .. })
    ));

    // Band out of bounds
    let suite = canonical_four_rung_suite();
    assert!(matches!(
        FabricApp::analyze_interference(&suite, 10_001),
        Err(AblationError::DomainBound { .. })
    ));

    // Duplicate pattern set
    let dup_set = vec![base_record(0, vec![]), base_record(0, vec![])];
    assert!(matches!(
        FabricApp::analyze_interference(&dup_set, 0),
        Err(AblationError::DomainBound { .. })
    ));

    // Zero pairwise runs
    let no_pairs = vec![base_record(0, vec![]), base_record(1, vec![Sdd])];
    assert!(matches!(
        FabricApp::analyze_interference(&no_pairs, 0),
        Err(AblationError::DomainBound { .. })
    ));
}

#[test]
fn json_facade_rejects_malformed_and_unknown_keys_as_invalid_json() {
    assert!(matches!(
        FabricApp::ingest_ablation_json(b"{not json"),
        Err(AblationError::InvalidJson { .. })
    ));
    let unknown_key = br#"{
        "rung_id": 0,
        "active_patterns": [],
        "llc_load_misses": 100,
        "l1_icache_load_misses": 50,
        "cu_launch_count": 10,
        "io_uring_overlap_bps": 5000,
        "treewy_zero_copy_rollbacks": 0,
        "raw_tok_s": 100.0,
        "effective_tok_s": 90.0,
        "mj_per_verified_task": 20.0,
        "rogue_field": 1
    }"#;
    assert!(matches!(
        FabricApp::ingest_ablation_json(unknown_key),
        Err(AblationError::InvalidJson { .. })
    ));
}
