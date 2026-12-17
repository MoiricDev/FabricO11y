use fabric_app::{
    EscalationPostureKind, EscalationPostureSample, FabricApp, MAX_EVAL_NLL_REGRESSION_MICRO_NATS,
    MAX_MOIRIC_RATCHET_INPUT_BYTES, MAX_SSE_P95_OVER_P50_BPS, MAX_UI_FRAME_P99_US,
    MIN_SERVING_VRAM_FREE_MIB, MIN_SSE_P95_OVER_P50_BPS, MetricRatchetTier, MoiricRatchetError,
    MoiricRatchetRequest, RATCHET_DEADBAND_BPS, RatchetSnapshot, RatchetVerdict,
};

fn baseline_incumbent() -> RatchetSnapshot {
    RatchetSnapshot {
        ns_per_tok: 20_000_000,
        dual_rail_uj_per_task: 1_000_000,
        eval_nll_micro_nats: 2_100_000,
        vram_free_serving_mib: 620,
        vram_idle_parked_mib: 0,
        ui_frame_p99_us: 12_000,
        sse_p95_over_p50_bps: 13_000,
    }
}

fn canonical_postures() -> Vec<EscalationPostureSample> {
    vec![
        EscalationPostureSample {
            posture: EscalationPostureKind::AutoEscalate,
            verified_pass_bps: 9_100,
            mean_dual_rail_uj: 950_000,
            mean_cloud_nusd: 420_000,
            mean_wall_us: 1_850_000,
            false_escalation_bps: 1_800,
        },
        EscalationPostureSample {
            posture: EscalationPostureKind::ConfirmEscalate,
            verified_pass_bps: 9_050,
            mean_dual_rail_uj: 820_000,
            mean_cloud_nusd: 190_000,
            mean_wall_us: 2_400_000,
            false_escalation_bps: 750,
        },
        EscalationPostureSample {
            posture: EscalationPostureKind::TwoBandHysteresis,
            verified_pass_bps: 9_250,
            mean_dual_rail_uj: 790_000,
            mean_cloud_nusd: 140_000,
            mean_wall_us: 1_620_000,
            false_escalation_bps: 420,
        },
    ]
}

fn promoting_request() -> MoiricRatchetRequest {
    let mut cand = baseline_incumbent();
    // Exact 50 bps improvement on ns_per_tok: 20_000_000 * 9_950 / 10_000 = 19_900_000.
    cand.ns_per_tok = 19_900_000;
    // Exact 50 bps non-regression boundary on dual_rail_uj_per_task: 1_005_000.
    cand.dual_rail_uj_per_task = 1_005_000;
    // Exact +500 micro-nats NLL boundary.
    cand.eval_nll_micro_nats = 2_100_500;
    // Exact 500 MiB free serving VRAM boundary.
    cand.vram_free_serving_mib = MIN_SERVING_VRAM_FREE_MIB;
    MoiricRatchetRequest {
        unpinned_power_verified: true,
        incumbent: baseline_incumbent(),
        candidate: cand,
        postures: canonical_postures(),
    }
}

#[test]
fn fabric_app_registers_moiric_ratchet_and_ui_projector_with_15_entries() {
    let caps = FabricApp::capabilities();
    assert_eq!(caps.len(), 15, "expected 15 active FabricO11y capabilities");
    let entry = caps
        .iter()
        .find(|c| c.id == "moiric-ratchet-and-ui-projector")
        .expect("missing moiric-ratchet-and-ui-projector capability");
    assert_eq!(entry.layer, "core");
    assert_eq!(entry.status, "active");
    assert_eq!(
        entry.owner,
        "fabric-core::moiric_ratchet::evaluate_moiric_ratchet"
    );
    assert_eq!(
        entry.api_surface,
        "fabric_app::FabricApp::evaluate_moiric_ratchet"
    );
    assert_eq!(entry.cli_command, "fabric evaluate-ratchet");
}

#[test]
fn promotes_at_exact_50_bps_deadband_and_boundaries_with_pareto_ranking() {
    let req = promoting_request();
    let report = FabricApp::evaluate_moiric_ratchet(&req).expect("valid promotion evaluation");
    assert_eq!(report.verdict, RatchetVerdict::Promote);
    assert_eq!(report.deadband_bps, RATCHET_DEADBAND_BPS);
    assert!(report.unpinned_power_verified);
    assert_eq!(report.ns_per_tok.tier, MetricRatchetTier::Improved);
    assert_eq!(report.ns_per_tok.improvement_bps, 50);
    assert_eq!(
        report.dual_rail_uj_per_task.tier,
        MetricRatchetTier::DeadbandNeutral
    );
    assert_eq!(report.dual_rail_uj_per_task.improvement_bps, -50);
    assert_eq!(
        report.eval_nll_delta_micro_nats,
        MAX_EVAL_NLL_REGRESSION_MICRO_NATS as i64
    );
    assert_eq!(report.vram_free_serving_mib, MIN_SERVING_VRAM_FREE_MIB);
    assert_eq!(report.vram_idle_parked_mib, 0);
    assert!(report.ui_responsive);
    assert!(report.rejection_reasons.is_empty());
    assert_eq!(report.report_sha256.len(), 64);

    // TwoBandHysteresis dominates both other postures on all 5 axes.
    assert_eq!(
        report.escalation_pareto.winning_posture,
        EscalationPostureKind::TwoBandHysteresis
    );
    assert_eq!(
        report.escalation_pareto.pareto_frontier,
        vec![EscalationPostureKind::TwoBandHysteresis]
    );
    let top = &report.escalation_pareto.ranked_postures[0];
    assert_eq!(top.posture, EscalationPostureKind::TwoBandHysteresis);
    assert_eq!(top.pareto_rank, 1);
    assert!(top.pareto_optimal);
    assert!(top.dominated_by.is_empty());
    assert_eq!(top.dominates.len(), 2);

    // Re-running with shuffled posture input yields byte-identical digest and ranking.
    let mut shuffled = req.clone();
    shuffled.postures.reverse();
    let report2 = FabricApp::evaluate_moiric_ratchet(&shuffled).expect("deterministic re-eval");
    assert_eq!(report, report2);
}

#[test]
fn holds_incumbent_inside_50_bps_deadband_and_rejects_boundary_regressions() {
    // 1. Inside 50 bps deadband on both primary axes -> HoldIncumbent.
    let mut neutral = promoting_request();
    neutral.candidate.ns_per_tok = 19_900_001; // 49.9995 bps -> strictly below 50 bps
    neutral.candidate.dual_rail_uj_per_task = 1_000_000;
    let hold = FabricApp::evaluate_moiric_ratchet(&neutral).expect("neutral deadband");
    assert_eq!(hold.verdict, RatchetVerdict::HoldIncumbent);
    assert_eq!(hold.ns_per_tok.tier, MetricRatchetTier::DeadbandNeutral);
    assert!(hold.rejection_reasons.is_empty());

    // 2. Regression by 1 unit past +50 bps deadband on dual_rail_uj_per_task -> Reject.
    let mut reg_uj = promoting_request();
    reg_uj.candidate.dual_rail_uj_per_task = 1_005_001;
    let r = FabricApp::evaluate_moiric_ratchet(&reg_uj).expect("regression verdict");
    assert_eq!(r.verdict, RatchetVerdict::Reject);
    assert_eq!(r.dual_rail_uj_per_task.tier, MetricRatchetTier::Regressed);
    assert!(
        r.rejection_reasons
            .iter()
            .any(|s| s.contains("dual_rail_uj_per_task"))
    );

    // 3. NLL regression +501 micro-nats -> Reject.
    let mut bad_nll = promoting_request();
    bad_nll.candidate.eval_nll_micro_nats = 2_100_501;
    let r_nll = FabricApp::evaluate_moiric_ratchet(&bad_nll).expect("nll reject");
    assert_eq!(r_nll.verdict, RatchetVerdict::Reject);
    assert_eq!(r_nll.eval_nll_delta_micro_nats, 501);

    // 4. VRAM reserve 499 MiB or non-zero idle parked VRAM -> Reject.
    let mut low_vram = promoting_request();
    low_vram.candidate.vram_free_serving_mib = MIN_SERVING_VRAM_FREE_MIB - 1;
    let r_vram = FabricApp::evaluate_moiric_ratchet(&low_vram).expect("vram reject");
    assert_eq!(r_vram.verdict, RatchetVerdict::Reject);

    let mut leaky_park = promoting_request();
    leaky_park.candidate.vram_idle_parked_mib = 1;
    let r_park = FabricApp::evaluate_moiric_ratchet(&leaky_park).expect("idle vram reject");
    assert_eq!(r_park.verdict, RatchetVerdict::Reject);

    // 5. UI responsiveness ceilings violated (p99 > 16_667 us or SSE > 20_000 bps) -> Reject.
    let mut slow_ui = promoting_request();
    slow_ui.candidate.ui_frame_p99_us = MAX_UI_FRAME_P99_US + 1;
    let r_ui = FabricApp::evaluate_moiric_ratchet(&slow_ui).expect("ui p99 reject");
    assert_eq!(r_ui.verdict, RatchetVerdict::Reject);
    assert!(!r_ui.ui_responsive);

    let mut jitter_sse = promoting_request();
    jitter_sse.candidate.sse_p95_over_p50_bps = MAX_SSE_P95_OVER_P50_BPS + 1;
    let r_sse = FabricApp::evaluate_moiric_ratchet(&jitter_sse).expect("sse reject");
    assert_eq!(r_sse.verdict, RatchetVerdict::Reject);
    assert!(!r_sse.ui_responsive);
}

#[test]
fn pareto_ranking_selects_empirical_winner_not_hardcoded_posture() {
    let mut req = promoting_request();
    req.postures = vec![
        EscalationPostureSample {
            posture: EscalationPostureKind::ConfirmEscalate,
            verified_pass_bps: 9_600,
            mean_dual_rail_uj: 700_000,
            mean_cloud_nusd: 90_000,
            mean_wall_us: 1_200_000,
            false_escalation_bps: 150,
        },
        EscalationPostureSample {
            posture: EscalationPostureKind::TwoBandHysteresis,
            verified_pass_bps: 9_100,
            mean_dual_rail_uj: 810_000,
            mean_cloud_nusd: 180_000,
            mean_wall_us: 1_500_000,
            false_escalation_bps: 400,
        },
        EscalationPostureSample {
            posture: EscalationPostureKind::AutoEscalate,
            verified_pass_bps: 9_300,
            mean_dual_rail_uj: 900_000,
            mean_cloud_nusd: 450_000,
            mean_wall_us: 1_100_000,
            false_escalation_bps: 1_200,
        },
    ];
    let report = FabricApp::evaluate_moiric_ratchet(&req).expect("empirical pareto");
    // ConfirmEscalate and AutoEscalate are mutually non-dominated (AutoEscalate has lower wall_us),
    // while TwoBandHysteresis is dominated by ConfirmEscalate.
    assert_eq!(
        report.escalation_pareto.pareto_frontier,
        vec![
            EscalationPostureKind::ConfirmEscalate,
            EscalationPostureKind::AutoEscalate,
        ]
    );
    // ConfirmEscalate wins strictly from higher verified_pass_bps on Front 1.
    assert_eq!(
        report.escalation_pareto.winning_posture,
        EscalationPostureKind::ConfirmEscalate
    );
}

#[test]
fn fails_closed_on_unpinned_power_and_invalid_domain_bounds() {
    let mut unpinned = promoting_request();
    unpinned.unpinned_power_verified = false;
    let err = FabricApp::evaluate_moiric_ratchet(&unpinned).unwrap_err();
    assert!(matches!(err, MoiricRatchetError::DomainBound { .. }));
    assert_eq!(err.code(), "unpinned_power_unverified");

    let mut zero_ns = promoting_request();
    zero_ns.incumbent.ns_per_tok = 0;
    assert_eq!(
        FabricApp::evaluate_moiric_ratchet(&zero_ns)
            .unwrap_err()
            .code(),
        "non_positive_metric"
    );

    let mut sub_unity_sse = promoting_request();
    sub_unity_sse.candidate.sse_p95_over_p50_bps = MIN_SSE_P95_OVER_P50_BPS - 1;
    assert_eq!(
        FabricApp::evaluate_moiric_ratchet(&sub_unity_sse)
            .unwrap_err()
            .code(),
        "sse_ratio_below_unity"
    );

    let mut dup_posture = promoting_request();
    dup_posture.postures.push(dup_posture.postures[0]);
    assert_eq!(
        FabricApp::evaluate_moiric_ratchet(&dup_posture)
            .unwrap_err()
            .code(),
        "duplicate_posture"
    );

    let mut empty_postures = promoting_request();
    empty_postures.postures.clear();
    assert_eq!(
        FabricApp::evaluate_moiric_ratchet(&empty_postures)
            .unwrap_err()
            .code(),
        "empty_postures"
    );
}

#[test]
fn strict_json_decoder_preserves_u64_above_2_53_and_rejects_hostile_tokens() {
    let lossless = br#"{
        "unpinned_power_verified": true,
        "incumbent": {
            "ns_per_tok": 9007199254740993,
            "dual_rail_uj_per_task": 9007199254740995,
            "eval_nll_micro_nats": 2100000,
            "vram_free_serving_mib": 620,
            "vram_idle_parked_mib": 0,
            "ui_frame_p99_us": 12000,
            "sse_p95_over_p50_bps": 13000
        },
        "candidate": {
            "ns_per_tok": 8900000000000000,
            "dual_rail_uj_per_task": 9007199254740995,
            "eval_nll_micro_nats": 2100000,
            "vram_free_serving_mib": 620,
            "vram_idle_parked_mib": 0,
            "ui_frame_p99_us": 12000,
            "sse_p95_over_p50_bps": 13000
        },
        "postures": [
            {
                "posture": "two_band_hysteresis",
                "verified_pass_bps": 9250,
                "mean_dual_rail_uj": 9007199254740997,
                "mean_cloud_nusd": 140000,
                "mean_wall_us": 1620000,
                "false_escalation_bps": 420
            }
        ]
    }"#;
    let report = FabricApp::evaluate_moiric_ratchet_json(lossless).expect("lossless u64 decode");
    assert_eq!(report.ns_per_tok.incumbent, 9_007_199_254_740_993);
    assert_eq!(
        report.dual_rail_uj_per_task.incumbent,
        9_007_199_254_740_995
    );
    assert_eq!(
        report.escalation_pareto.ranked_postures[0].mean_dual_rail_uj,
        9_007_199_254_740_997
    );

    let hostile_cases: &[&[u8]] = &[
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":-0,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"candidate":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"postures":[]}"#,
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":-1e-60,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"candidate":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"postures":[]}"#,
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":1000.0,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"candidate":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"postures":[]}"#,
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":null,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"candidate":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"postures":[]}"#,
        br#"{"unpinned_power_verified":true,"unknown":1,"incumbent":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"candidate":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"postures":[]}"#,
        br#"{"unpinned_power_verified":true,"unpinned\u005fpower_verified":true,"incumbent":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"candidate":{"ns_per_tok":1,"dual_rail_uj_per_task":1,"eval_nll_micro_nats":1,"vram_free_serving_mib":500,"vram_idle_parked_mib":0,"ui_frame_p99_us":1000,"sse_p95_over_p50_bps":10000},"postures":[]}"#,
    ];
    for case in hostile_cases {
        let err = FabricApp::evaluate_moiric_ratchet_json(case).unwrap_err();
        assert!(
            err.is_json_syntax_error(),
            "expected syntax error, got {err}"
        );
    }

    assert_eq!(MAX_MOIRIC_RATCHET_INPUT_BYTES, 16 * 1024 * 1024);
}
