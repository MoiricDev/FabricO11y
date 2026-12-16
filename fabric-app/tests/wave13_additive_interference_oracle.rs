use fabric_app::{
    AblationError, AblationRecord, DEFAULT_ADDITIVE_BAND_BPS, FabricApp,
    InterferenceAnalysisOptions, InterferenceClass, InterferenceCoordinate,
    MAX_ABLATION_METRIC_MAGNITUDE, MetricPolarity, PostVonNeumannPattern, compute_delta_log_bps,
    throughput_micro_to_ns_per_tok,
};

/// Exact 15-record Wave 12 `g15_w12_4rung_ablation.json` receipts captured on `g15-01`.
fn wave12_g15_receipts() -> Vec<AblationRecord> {
    use PostVonNeumannPattern::{Cows, Hww, Lar, Lsf, Rcl, Sdd};
    let rec = |rung_id,
               active_patterns,
               raw_tok_s,
               effective_tok_s,
               mj_per_verified_task,
               llc_load_misses,
               l1_icache_load_misses,
               cu_launch_count,
               io_uring_overlap_bps,
               treewy_zero_copy_rollbacks| AblationRecord {
        rung_id,
        active_patterns,
        llc_load_misses,
        l1_icache_load_misses,
        cu_launch_count,
        io_uring_overlap_bps,
        treewy_zero_copy_rollbacks,
        raw_tok_s,
        effective_tok_s,
        mj_per_verified_task,
        gpu_nvml_uj_per_task: None,
        cpu_rapl_uj_per_task: None,
    };

    vec![
        rec(0, vec![], 46.091, 35.951, 86.784, 152_918, 11, 300, 0, 96),
        rec(1, vec![Sdd], 46.624, 36.367, 85.792, 152_918, 11, 1, 0, 96),
        rec(1, vec![Lsf], 52.195, 40.712, 76.636, 38_565, 11, 300, 0, 96),
        rec(
            1,
            vec![Rcl],
            46.627,
            36.369,
            85.788,
            275_852,
            11,
            300,
            0,
            96,
        ),
        rec(1, vec![Hww], 46.854, 36.546, 85.372, 152_918, 6, 300, 0, 96),
        rec(
            1,
            vec![Cows],
            46.087,
            40.557,
            76.930,
            152_918,
            11,
            300,
            0,
            72,
        ),
        rec(
            1,
            vec![Lar],
            49.249,
            39.399,
            79.190,
            152_476,
            11,
            300,
            9_999,
            96,
        ),
        rec(
            2,
            vec![Lsf, Lar],
            59.109,
            47.287,
            65.980,
            36_989,
            11,
            300,
            9_999,
            96,
        ),
        rec(
            2,
            vec![Rcl, Cows],
            50.764,
            44.672,
            69.842,
            151_612,
            11,
            300,
            0,
            64,
        ),
        rec(
            2,
            vec![Rcl, Lar],
            48.204,
            38.563,
            80.907,
            284_120,
            11,
            300,
            9_200,
            96,
        ),
        rec(
            2,
            vec![Sdd, Lar],
            49.870,
            39.896,
            78.203,
            152_476,
            11,
            1,
            9_999,
            96,
        ),
        rec(
            2,
            vec![Sdd, Hww],
            47.405,
            36.976,
            84.380,
            152_918,
            6,
            1,
            0,
            96,
        ),
        rec(
            1,
            vec![Lsf, Rcl, Cows],
            58.268,
            51.276,
            60.847,
            37_259,
            11,
            300,
            0,
            64,
        ),
        rec(
            2,
            vec![Lsf, Rcl, Cows, Lar],
            68.620,
            61.758,
            50.520,
            36_989,
            11,
            300,
            9_999,
            64,
        ),
        rec(
            3,
            vec![Sdd, Lsf, Rcl, Hww, Cows, Lar],
            71.592,
            65.865,
            47.370,
            36_989,
            6,
            1,
            9_999,
            64,
        ),
    ]
}

fn minimal_dual_rail_suite(rates_and_rails: [(f64, u64, u64); 4]) -> Vec<AblationRecord> {
    use PostVonNeumannPattern::{Lsf, Sdd};
    let specs = [
        (0u8, vec![]),
        (1u8, vec![Sdd]),
        (1u8, vec![Lsf]),
        (2u8, vec![Sdd, Lsf]),
    ];
    specs
        .into_iter()
        .zip(rates_and_rails)
        .map(
            |((rung_id, active_patterns), (eff, gpu_uj, cpu_uj))| AblationRecord {
                rung_id,
                active_patterns,
                llc_load_misses: 100_000,
                l1_icache_load_misses: 10,
                cu_launch_count: 100,
                io_uring_overlap_bps: 5_000,
                treewy_zero_copy_rollbacks: 16,
                raw_tok_s: eff * 1.1,
                effective_tok_s: eff,
                mj_per_verified_task: (gpu_uj + cpu_uj) as f64 / 1_000.0,
                gpu_nvml_uj_per_task: Some(gpu_uj),
                cpu_rapl_uj_per_task: Some(cpu_uj),
            },
        )
        .collect()
}

#[test]
fn reciprocal_ns_per_tok_conversion_is_exact_and_fails_closed_on_zero_rate() {
    assert_eq!(DEFAULT_ADDITIVE_BAND_BPS, 50);
    assert_eq!(
        InterferenceCoordinate::default(),
        InterferenceCoordinate::AdditiveEffectiveNsPerTok
    );
    assert_eq!(
        throughput_micro_to_ns_per_tok(35_951_000).expect("baseline ns/tok"),
        27_815_637
    );
    assert_eq!(
        throughput_micro_to_ns_per_tok(100_000_000).expect("100 tok/s -> 10 ms/tok"),
        10_000_000
    );
    assert_eq!(
        throughput_micro_to_ns_per_tok(1).expect("minimum positive micro rate"),
        1_000_000_000_000_000
    );
    assert!(matches!(
        throughput_micro_to_ns_per_tok(0),
        Err(AblationError::DomainBound {
            code: "zero_throughput_rate",
            ..
        })
    ));

    // Zero effective throughput must fail closed under AdditiveEffectiveNsPerTok.
    let mut zero_suite = minimal_dual_rail_suite([
        (0.0, 50_000, 20_000),
        (10.0, 45_000, 18_000),
        (12.0, 44_000, 17_000),
        (15.0, 40_000, 15_000),
    ]);
    zero_suite[0].raw_tok_s = 10.0;
    assert!(matches!(
        FabricApp::analyze_interference_with_options(
            &zero_suite,
            InterferenceAnalysisOptions::default(),
        ),
        Err(AblationError::DomainBound {
            code: "zero_throughput_rate",
            ..
        })
    ));

    // Zero raw throughput must fail closed under AdditiveRawNsPerTok.
    zero_suite[0].raw_tok_s = 0.0;
    assert!(matches!(
        FabricApp::analyze_interference_with_options(
            &zero_suite,
            InterferenceAnalysisOptions {
                coordinate: InterferenceCoordinate::AdditiveRawNsPerTok,
                additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
                require_live_joules: false,
            },
        ),
        Err(AblationError::DomainBound {
            code: "zero_throughput_rate",
            ..
        })
    ));
}

#[test]
fn wave12_g15_receipts_debias_sdd_hww_and_sdd_lar_while_preserving_physical_couplings() {
    use PostVonNeumannPattern::{Cows, Hww, Lar, Lsf, Rcl, Sdd};
    let receipts = wave12_g15_receipts();

    // 1. Default Wave 13 additive coordinate (AdditiveEffectiveNsPerTok, 50 bps band)
    let additive = FabricApp::analyze_interference_with_options(
        &receipts,
        InterferenceAnalysisOptions::default(),
    )
    .expect("default additive interference analysis");

    assert_eq!(
        additive.coordinate,
        InterferenceCoordinate::AdditiveEffectiveNsPerTok
    );
    assert_eq!(additive.additive_band_bps, DEFAULT_ADDITIVE_BAND_BPS);
    assert!(!additive.unpinned_power_verified);
    assert_eq!(additive.pairs.len(), 5);
    assert_eq!(additive.additive_pairs, 2);
    assert_eq!(additive.constructive_pairs, 2);
    assert_eq!(additive.destructive_pairs, 1);

    fn find_pair(
        m: &fabric_app::InterferenceMatrix,
        a: PostVonNeumannPattern,
        b: PostVonNeumannPattern,
    ) -> &fabric_app::PairwiseInterferenceEntry {
        m.pairs
            .iter()
            .find(|p| p.pattern_a == a && p.pattern_b == b)
            .unwrap_or_else(|| panic!("missing pair ({a}, {b})"))
    }

    // Orthogonal pairs falsely labeled constructive in Wave 12 1/T space become additive.
    let sdd_hww = find_pair(&additive, Sdd, Hww);
    assert_eq!(sdd_hww.overall_classification, InterferenceClass::Additive);
    assert_eq!(sdd_hww.delta_ab, -25);
    assert_eq!(sdd_hww.delta_bps, Some(0));
    assert_eq!(sdd_hww.sigma_bps, Some(0));
    assert_eq!(sdd_hww.delta_log_bps, Some(2));

    let sdd_lar = find_pair(&additive, Sdd, Lar);
    assert_eq!(sdd_lar.overall_classification, InterferenceClass::Additive);
    assert_eq!(sdd_lar.delta_ab, 1_996);
    assert_eq!(sdd_lar.delta_bps, Some(1));
    assert_eq!(sdd_lar.sigma_bps, Some(-7));
    assert_eq!(sdd_lar.delta_log_bps, Some(10));

    // Genuine physical silicon couplings preserve exact classifications and magnitudes.
    let lsf_lar = find_pair(&additive, Lsf, Lar);
    assert_eq!(
        lsf_lar.overall_classification,
        InterferenceClass::Constructive
    );
    assert_eq!(lsf_lar.delta_ab, -981_038);
    assert_eq!(lsf_lar.delta_bps, Some(-353));
    assert_eq!(lsf_lar.sigma_bps, Some(1_725));
    assert_eq!(lsf_lar.delta_log_bps, Some(581));

    let rcl_cows = find_pair(&additive, Rcl, Cows);
    assert_eq!(
        rcl_cows.overall_classification,
        InterferenceClass::Constructive
    );
    assert_eq!(rcl_cows.delta_ab, -1_951_577);
    assert_eq!(rcl_cows.delta_bps, Some(-702));
    assert_eq!(rcl_cows.sigma_bps, Some(5_610));
    assert_eq!(rcl_cows.delta_log_bps, Some(851));

    let rcl_lar = find_pair(&additive, Rcl, Lar);
    assert_eq!(
        rcl_lar.overall_classification,
        InterferenceClass::Destructive
    );
    assert_eq!(rcl_lar.delta_ab, 869_931);
    assert_eq!(rcl_lar.delta_bps, Some(313));
    assert_eq!(rcl_lar.sigma_bps, Some(-3_159));
    assert_eq!(rcl_lar.delta_log_bps, Some(-330));

    // 2. Explicit ThroughputMicroTokS with 0 bps deadband reproduces the Wave 12 1/T convexity trap.
    let legacy = FabricApp::analyze_interference_with_options(
        &receipts,
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::ThroughputMicroTokS,
            additive_band_bps: 0,
            require_live_joules: false,
        },
    )
    .expect("explicit throughput coordinate");
    assert_eq!(
        legacy.coordinate,
        InterferenceCoordinate::ThroughputMicroTokS
    );
    assert_eq!(
        find_pair(&legacy, Sdd, Hww).overall_classification,
        InterferenceClass::Constructive
    );
    assert_eq!(
        find_pair(&legacy, Sdd, Lar).overall_classification,
        InterferenceClass::Constructive
    );

    // 3. Metamorphic invariant: delta_log_bps is coordinate-invariant between tok/s and ns/tok
    //    (within <= 1 bps from integer reciprocal truncation).
    for pair_add in &additive.pairs {
        let pair_leg = find_pair(&legacy, pair_add.pattern_a, pair_add.pattern_b);
        let log_add = pair_add.delta_log_bps.expect("positive additive rates");
        let log_leg = pair_leg.delta_log_bps.expect("positive throughput rates");
        assert!(
            (log_add - log_leg).abs() <= 1,
            "delta_log_bps must be reciprocal-coordinate invariant for ({}, {}): add={log_add} leg={log_leg}",
            pair_add.pattern_a,
            pair_add.pattern_b
        );
    }
}

#[test]
fn integer_fixed_point_delta_log_bps_satisfies_exact_identities_and_overflow_safety() {
    // ln(1) == 0
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::HigherIsBetter, 100, 200, 300, 600).unwrap(),
        Some(0)
    );
    // ln(2) * 10000 = 6931.47 -> 6931 bps
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::HigherIsBetter, 100, 100, 100, 200).unwrap(),
        Some(6_931)
    );
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::LowerIsBetter, 100, 100, 100, 200).unwrap(),
        Some(-6_931)
    );
    // ln(4) * 10000 = 13862.94 -> 13863 bps
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::HigherIsBetter, 100, 100, 100, 400).unwrap(),
        Some(13_863)
    );
    // ln(1/4) * 10000 = -13863 bps (LowerIsBetter -> +13863 bps)
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::LowerIsBetter, 400, 400, 400, 100).unwrap(),
        Some(13_863)
    );
    // ln(e) * 10000 = 10000 bps
    assert_eq!(
        compute_delta_log_bps(
            MetricPolarity::HigherIsBetter,
            10_000_000,
            10_000_000,
            10_000_000,
            27_182_818
        )
        .unwrap(),
        Some(10_000)
    );
    // Zero term returns None (undefined log)
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::HigherIsBetter, 0, 100, 100, 100).unwrap(),
        None
    );
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::LowerIsBetter, 100, 100, 100, 0).unwrap(),
        None
    );
    // Large magnitudes near MAX_ABLATION_METRIC_MAGNITUDE must never overflow u128/i64
    let big = MAX_ABLATION_METRIC_MAGNITUDE as i64;
    let half = big / 2;
    assert_eq!(
        compute_delta_log_bps(MetricPolarity::HigherIsBetter, big, half, big, big).unwrap(),
        Some(6_931)
    );
}

#[test]
fn dual_rail_silicon_joules_and_unpinned_power_verification_fail_closed() {
    // 1. Omitted dual-rail fields fail closed under DualRailSiliconUjPerTask or require_live_joules.
    let receipts = wave12_g15_receipts();
    for opts in [
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::DualRailSiliconUjPerTask,
            additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
            require_live_joules: false,
        },
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::AdditiveEffectiveNsPerTok,
            additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
            require_live_joules: true,
        },
    ] {
        assert!(matches!(
            FabricApp::analyze_interference_with_options(&receipts, opts),
            Err(AblationError::DomainBound {
                code: "missing_dual_rail_joules",
                ..
            })
        ));
    }

    // Half-populated dual rail (GPU present, CPU missing) also fails closed.
    let mut half_suite = minimal_dual_rail_suite([
        (35.0, 60_000, 28_000),
        (40.0, 50_000, 24_000),
        (45.0, 48_000, 20_000),
        (55.0, 35_000, 16_000),
    ]);
    half_suite[2].cpu_rapl_uj_per_task = None;
    assert!(matches!(
        FabricApp::analyze_interference_with_options(
            &half_suite,
            InterferenceAnalysisOptions {
                coordinate: InterferenceCoordinate::DualRailSiliconUjPerTask,
                additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
                require_live_joules: true,
            },
        ),
        Err(AblationError::DomainBound {
            code: "missing_dual_rail_joules",
            ..
        })
    ));

    // 2. Hostile u64::MAX and dual-rail sum overflow fail closed without panic.
    let mut hostile = half_suite[0].clone();
    hostile.gpu_nvml_uj_per_task = Some(u64::MAX);
    assert!(matches!(
        FabricApp::ingest_ablation(&hostile),
        Err(AblationError::ArithmeticOverflow { .. })
    ));
    hostile.gpu_nvml_uj_per_task = Some(MAX_ABLATION_METRIC_MAGNITUDE);
    hostile.cpu_rapl_uj_per_task = Some(1);
    assert!(matches!(
        FabricApp::ingest_ablation(&hostile),
        Err(AblationError::ArithmeticOverflow { .. })
    ));

    // 3. Synthetic constant-Watt power (3.120 W locked across distinct latencies) triggers rejection.
    let constant_watt_suite = minimal_dual_rail_suite([
        (35.951, 60_000, 26_784), // 86_784 * 35.951 = 3.11997 W
        (40.712, 52_000, 24_636), // 76_636 * 40.712 = 3.12000 W
        (47.287, 45_000, 20_980), // 65_980 * 47.287 = 3.12000 W
        (65.865, 32_000, 15_370), // 47_370 * 65.865 = 3.12003 W
    ]);
    // Without require_live_joules, analysis runs but flags unpinned_power_verified = false.
    let unverified = FabricApp::analyze_interference_with_options(
        &constant_watt_suite,
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::DualRailSiliconUjPerTask,
            additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
            require_live_joules: false,
        },
    )
    .expect("dual-rail without require_live_joules");
    assert!(!unverified.unpinned_power_verified);

    // With require_live_joules = true, constant-Watt power is rejected fail-closed.
    assert!(matches!(
        FabricApp::analyze_interference_with_options(
            &constant_watt_suite,
            InterferenceAnalysisOptions {
                coordinate: InterferenceCoordinate::DualRailSiliconUjPerTask,
                additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
                require_live_joules: true,
            },
        ),
        Err(AblationError::DomainBound {
            code: "synthetic_constant_power",
            ..
        })
    ));

    // 4. Fewer than 3 distinct latencies fails closed under require_live_joules.
    let two_latencies = minimal_dual_rail_suite([
        (40.0, 60_000, 28_000),
        (40.0, 52_000, 25_000),
        (50.0, 48_000, 20_000),
        (50.0, 35_000, 16_000),
    ]);
    assert!(matches!(
        FabricApp::analyze_interference_with_options(
            &two_latencies,
            InterferenceAnalysisOptions {
                coordinate: InterferenceCoordinate::DualRailSiliconUjPerTask,
                additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
                require_live_joules: true,
            },
        ),
        Err(AblationError::DomainBound {
            code: "insufficient_distinct_latencies",
            ..
        })
    ));

    // 5. Boundary around 0.05% (1 / 2000): 0.04% spread rejected, 0.10% spread accepted.
    let within_004_pct = minimal_dual_rail_suite([
        (10.0, 50_000, 50_000), // power = 1_000_000
        (20.0, 25_000, 25_010), // power = 1_000_200
        (40.0, 12_500, 12_510), // power = 1_000_400 (0.04% <= 0.05%)
        (50.0, 10_000, 10_004), // power = 1_000_200
    ]);
    assert!(matches!(
        FabricApp::analyze_interference_with_options(
            &within_004_pct,
            InterferenceAnalysisOptions {
                coordinate: InterferenceCoordinate::DualRailSiliconUjPerTask,
                additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
                require_live_joules: true,
            },
        ),
        Err(AblationError::DomainBound {
            code: "synthetic_constant_power",
            ..
        })
    ));

    // 6. Genuine unpinned dual-rail NVML + RAPL telemetry passes with unpinned_power_verified = true.
    let live_dual_rail = minimal_dual_rail_suite([
        (35.0, 60_000, 28_000), // total = 88_000 uJ, power = 3.080 W
        (40.0, 50_000, 26_000), // total = 76_000 uJ, power = 3.040 W
        (45.0, 52_000, 22_000), // total = 74_000 uJ, power = 3.330 W
        (55.0, 36_000, 16_000), // total = 52_000 uJ, power = 2.860 W
    ]);
    let verified = FabricApp::analyze_interference_with_options(
        &live_dual_rail,
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::DualRailSiliconUjPerTask,
            additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
            require_live_joules: true,
        },
    )
    .expect("live unpinned dual-rail telemetry");
    assert_eq!(
        verified.coordinate,
        InterferenceCoordinate::DualRailSiliconUjPerTask
    );
    assert!(verified.unpinned_power_verified);
    let pair = &verified.pairs[0];
    // Delta = 52_000 - 76_000 - 74_000 + 88_000 = -10_000 uJ (LowerIsBetter -> Constructive)
    assert_eq!(pair.delta_ab, -10_000);
    assert_eq!(pair.overall_classification, InterferenceClass::Constructive);
    assert!(pair.sigma_bps.unwrap() > 0);
    assert!(pair.delta_log_bps.unwrap() > 0);
}

#[test]
fn llc_load_misses_and_additive_raw_ns_coordinates_select_primary_axis_cleanly() {
    use PostVonNeumannPattern::{Lsf, Sdd};
    let mut suite = minimal_dual_rail_suite([
        (100.0, 50_000, 20_000),
        (100.0, 48_000, 19_000),
        (100.0, 49_000, 18_000),
        (100.0, 45_000, 16_000),
    ]);
    suite[0].llc_load_misses = 200_000;
    suite[1].llc_load_misses = 150_000;
    suite[2].llc_load_misses = 160_000;
    suite[3].llc_load_misses = 80_000; // delta = 80k - 150k - 160k + 200k = -30_000 (Constructive)

    let llc_mat = FabricApp::analyze_interference_with_options(
        &suite,
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::LlcLoadMisses,
            additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
            require_live_joules: false,
        },
    )
    .expect("llc coordinate");
    assert_eq!(llc_mat.coordinate, InterferenceCoordinate::LlcLoadMisses);
    assert_eq!(llc_mat.pairs[0].pattern_a, Sdd);
    assert_eq!(llc_mat.pairs[0].pattern_b, Lsf);
    assert_eq!(llc_mat.pairs[0].delta_ab, -30_000);
    assert_eq!(
        llc_mat.pairs[0].overall_classification,
        InterferenceClass::Constructive
    );

    // AdditiveRawNsPerTok on Wave 12 receipts preserves LSF x LAR constructive & RCL x LAR destructive.
    let raw_mat = FabricApp::analyze_interference_with_options(
        &wave12_g15_receipts(),
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::AdditiveRawNsPerTok,
            additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
            require_live_joules: false,
        },
    )
    .expect("additive raw ns coordinate");
    assert_eq!(
        raw_mat.coordinate,
        InterferenceCoordinate::AdditiveRawNsPerTok
    );
    assert_eq!(raw_mat.additive_pairs, 2);
    assert_eq!(raw_mat.constructive_pairs, 2);
    assert_eq!(raw_mat.destructive_pairs, 1);
}
