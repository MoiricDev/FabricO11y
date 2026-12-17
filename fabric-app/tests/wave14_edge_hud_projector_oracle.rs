use fabric_app::{
    ApplianceState, EdgeHudError, EdgeHudSessionTelemetry, FabricApp, MAX_EDGE_HUD_INPUT_BYTES,
    MIN_SERVING_DRAFT_TAU_MICRO, MIN_SERVING_VRAM_RESERVE_MIB, MeshBindScope,
};

fn valid_serving_telemetry() -> EdgeHudSessionTelemetry {
    EdgeHudSessionTelemetry {
        appliance_state: ApplianceState::Serving,
        t0_vram_used_mib: 3_473,
        t0_vram_total_mib: 4_096,
        t1_ram_used_mib: 1_840,
        t2_nvme_cold_fetches: 12,
        t2_queue_slack_skipped: 8,
        draft_accepted_tau_micro: 2_750_000,
        active_capsule_epoch: 42,
        ttft_us: 42_500,
        inter_burst_p50_us: 18_200,
        gpu_nvml_mw: 18_500,
        cpu_rapl_mw: 12_400,
        turn_gpu_nvml_uj: 92_000,
        turn_cpu_rapl_uj: 61_000,
        mesh_bind_scope: MeshBindScope::AuthenticatedMesh,
    }
}

fn valid_idle_parked_telemetry() -> EdgeHudSessionTelemetry {
    EdgeHudSessionTelemetry {
        appliance_state: ApplianceState::IdleParked,
        t0_vram_used_mib: 0,
        t0_vram_total_mib: 4_096,
        t1_ram_used_mib: 512,
        t2_nvme_cold_fetches: 0,
        t2_queue_slack_skipped: 0,
        draft_accepted_tau_micro: 0,
        active_capsule_epoch: 42,
        ttft_us: 0,
        inter_burst_p50_us: 0,
        gpu_nvml_mw: 4_200,
        cpu_rapl_mw: 6_100,
        turn_gpu_nvml_uj: 0,
        turn_cpu_rapl_uj: 0,
        mesh_bind_scope: MeshBindScope::Loopback,
    }
}

#[test]
fn fabric_app_registers_edge_hud_session_projector_with_14_entries() {
    let caps = FabricApp::capabilities();
    assert_eq!(caps.len(), 14, "expected 14 active FabricO11y capabilities");
    let entry = caps
        .iter()
        .find(|c| c.id == "edge-hud-session-projector")
        .expect("missing edge-hud-session-projector capability");
    assert_eq!(
        entry.owner,
        "fabric-core::edge_hud::project_edge_hud_session"
    );
    assert_eq!(entry.layer, "core");
    assert_eq!(entry.status, "active");
    assert_eq!(entry.api_surface, "fabric_app::FabricApp::project_edge_hud");
    assert_eq!(entry.cli_command, "fabric project-edge-hud");
    assert!(entry.input_formats.contains(&"json"));
    assert!(entry.output_formats.contains(&"json"));
    assert!(entry.output_formats.contains(&"hud"));
}

#[test]
fn serving_session_projects_exact_fields_hud_lines_and_sha256_digests() {
    assert_eq!(MIN_SERVING_VRAM_RESERVE_MIB, 256);
    assert_eq!(MIN_SERVING_DRAFT_TAU_MICRO, 1_000_000);

    let telemetry = valid_serving_telemetry();
    let proj = FabricApp::project_edge_hud(&telemetry).expect("valid serving session");

    assert_eq!(proj.appliance_state, ApplianceState::Serving);
    assert_eq!(proj.mesh_bind_scope, MeshBindScope::AuthenticatedMesh);
    assert_eq!(proj.active_capsule_epoch, 42);
    assert_eq!(proj.t0_vram_used_mib, 3_473);
    assert_eq!(proj.t0_vram_total_mib, 4_096);
    assert_eq!(proj.t0_vram_free_mib, 623);
    assert_eq!(proj.t1_ram_used_mib, 1_840);
    assert_eq!(proj.t2_nvme_cold_fetches, 12);
    assert_eq!(proj.t2_queue_slack_skipped, 8);
    assert_eq!(proj.t2_slack_skip_bps, 4_000);
    assert_eq!(proj.draft_accepted_tau_micro, 2_750_000);
    assert_eq!(proj.ttft_us, 42_500);
    assert_eq!(proj.inter_burst_p50_us, 18_200);
    assert_eq!(proj.gpu_nvml_mw, 18_500);
    assert_eq!(proj.cpu_rapl_mw, 12_400);
    assert_eq!(proj.total_power_mw, 30_900);
    assert_eq!(proj.turn_gpu_nvml_uj, 92_000);
    assert_eq!(proj.turn_cpu_rapl_uj, 61_000);
    assert_eq!(proj.turn_total_energy_uj, 153_000);
    assert!(proj.dual_rail_energy_verified);
    assert!(proj.vram_reserve_verified);
    assert_eq!(proj.projection_sha256.len(), 64);
    assert_eq!(proj.hud_text_sha256.len(), 64);
    assert!(
        proj.projection_sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert!(
        proj.hud_text_sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );

    assert_eq!(proj.hud_lines.len(), 6);
    assert!(proj.hud_lines[0].contains("state=serving"));
    assert!(proj.hud_lines[0].contains("scope=authenticated_mesh"));
    assert!(proj.hud_lines[0].contains("epoch=42"));
    assert!(proj.hud_lines[1].contains("used=3473 MiB"));
    assert!(proj.hud_lines[1].contains("free=623 MiB"));
    assert!(proj.hud_lines[1].contains("total=4096 MiB"));
    assert!(proj.hud_lines[2].contains("t1_ram=1840 MiB"));
    assert!(proj.hud_lines[2].contains("t2_cold=12"));
    assert!(proj.hud_lines[2].contains("t2_slack_skip=8"));
    assert!(proj.hud_lines[3].contains("tau=2.750000"));
    assert!(proj.hud_lines[3].contains("ttft_us=42500"));
    assert!(proj.hud_lines[3].contains("burst_p50_us=18200"));
    assert!(proj.hud_lines[4].contains("gpu=18500 mW"));
    assert!(proj.hud_lines[4].contains("cpu=12400 mW"));
    assert!(proj.hud_lines[4].contains("total=30900 mW"));
    assert!(proj.hud_lines[4].contains("gpu:92000+cpu:61000=153000"));
    assert_eq!(
        proj.hud_lines[5],
        format!("SHA256   | {}", proj.projection_sha256)
    );

    let text = proj.hud_text();
    assert!(text.ends_with('\n'));
    assert_eq!(text.lines().count(), 6);

    // Determinism & sensitivity: mutating one field changes both SHA-256 digests.
    let mut mutated = telemetry;
    mutated.active_capsule_epoch += 1;
    let proj_mut = FabricApp::project_edge_hud(&mutated).expect("valid mutated serving session");
    assert_ne!(proj.projection_sha256, proj_mut.projection_sha256);
    assert_ne!(proj.hud_text_sha256, proj_mut.hud_text_sha256);
}

#[test]
fn idle_parked_session_accepts_zero_vram_and_zero_turn_energy() {
    let proj = FabricApp::project_edge_hud(&valid_idle_parked_telemetry())
        .expect("idle_parked with 0 MiB VRAM must pass");
    assert_eq!(proj.appliance_state, ApplianceState::IdleParked);
    assert_eq!(proj.mesh_bind_scope, MeshBindScope::Loopback);
    assert_eq!(proj.t0_vram_used_mib, 0);
    assert_eq!(proj.t0_vram_free_mib, 4_096);
    assert_eq!(proj.total_power_mw, 10_300);
    assert_eq!(proj.turn_total_energy_uj, 0);
    assert!(!proj.dual_rail_energy_verified);
    assert!(proj.vram_reserve_verified);
    assert!(proj.hud_lines[0].contains("state=idle_parked"));
    assert!(proj.hud_lines[0].contains("scope=loopback"));
    assert!(proj.hud_lines[1].contains("used=0 MiB"));
}

#[test]
fn fail_closed_domain_invariants_reject_parked_vram_reserve_energy_tau_and_overflow() {
    // 1. idle_parked with t0_vram_used_mib > 0 (even 1 MiB or OpenRM 309 MiB leak) MUST fail.
    for leaked_mib in [1, 309] {
        let mut t = valid_idle_parked_telemetry();
        t.t0_vram_used_mib = leaked_mib;
        let err = FabricApp::project_edge_hud(&t).unwrap_err();
        assert_eq!(err.code(), "idle_parked_vram_nonzero");
        assert!(!err.is_json_syntax_error());
    }

    // 2. serving VRAM reserve exact boundary: 256 passes, 255 fails.
    let mut exact_reserve = valid_serving_telemetry();
    exact_reserve.t0_vram_total_mib = 4_096;
    exact_reserve.t0_vram_used_mib = 4_096 - 256;
    let ok_reserve = FabricApp::project_edge_hud(&exact_reserve).expect("exact 256 MiB passes");
    assert_eq!(ok_reserve.t0_vram_free_mib, 256);

    let mut short_reserve = exact_reserve;
    short_reserve.t0_vram_used_mib = 4_096 - 255;
    let err = FabricApp::project_edge_hud(&short_reserve).unwrap_err();
    assert_eq!(err.code(), "vram_reserve_below_floor");
    assert!(!err.is_json_syntax_error());

    // 3. t0_vram_used_mib > t0_vram_total_mib fails in both states.
    let mut over_total = valid_serving_telemetry();
    over_total.t0_vram_used_mib = over_total.t0_vram_total_mib + 1;
    let err = FabricApp::project_edge_hud(&over_total).unwrap_err();
    assert_eq!(err.code(), "vram_used_exceeds_total");

    // 4. serving dual-rail energy: GPU==0 or CPU==0 fails; 1+1 passes.
    let mut zero_gpu = valid_serving_telemetry();
    zero_gpu.turn_gpu_nvml_uj = 0;
    assert_eq!(
        FabricApp::project_edge_hud(&zero_gpu).unwrap_err().code(),
        "serving_zero_dual_rail_energy"
    );

    let mut zero_cpu = valid_serving_telemetry();
    zero_cpu.turn_cpu_rapl_uj = 0;
    assert_eq!(
        FabricApp::project_edge_hud(&zero_cpu).unwrap_err().code(),
        "serving_zero_dual_rail_energy"
    );

    let mut min_energy = valid_serving_telemetry();
    min_energy.turn_gpu_nvml_uj = 1;
    min_energy.turn_cpu_rapl_uj = 1;
    assert_eq!(
        FabricApp::project_edge_hud(&min_energy)
            .expect("1+1 dual rail passes")
            .turn_total_energy_uj,
        2
    );

    // 5. serving draft_accepted_tau_micro boundary: 1_000_000 passes, 999_999 fails.
    let mut min_tau = valid_serving_telemetry();
    min_tau.draft_accepted_tau_micro = 1_000_000;
    assert_eq!(
        FabricApp::project_edge_hud(&min_tau)
            .expect("tau == 1_000_000 passes")
            .draft_accepted_tau_micro,
        1_000_000
    );

    let mut low_tau = valid_serving_telemetry();
    low_tau.draft_accepted_tau_micro = 999_999;
    assert_eq!(
        FabricApp::project_edge_hud(&low_tau).unwrap_err().code(),
        "draft_tau_below_unity"
    );

    // 6. Checked arithmetic overflow on turn_gpu_nvml_uj + turn_cpu_rapl_uj > u64::MAX.
    let mut energy_ovf = valid_serving_telemetry();
    energy_ovf.turn_gpu_nvml_uj = u64::MAX;
    energy_ovf.turn_cpu_rapl_uj = 1;
    let err = FabricApp::project_edge_hud(&energy_ovf).unwrap_err();
    assert!(matches!(err, EdgeHudError::ArithmeticOverflow { .. }));
    assert_eq!(err.code(), "arithmetic_overflow");
    assert!(!err.is_json_syntax_error());
}

#[test]
fn lossless_u64_json_decoding_preserves_values_above_f64_mantissa_and_canonicalizes_key_order() {
    let hi_epoch: u64 = (1u64 << 53) + 1; // 9007199254740993 (rounds in IEEE-754 f64!)
    let max_u64: u64 = u64::MAX; // 18446744073709551615
    let json_a = format!(
        r#"{{
            "appliance_state": "serving",
            "t0_vram_used_mib": 3473,
            "t0_vram_total_mib": 4096,
            "t1_ram_used_mib": 9007199254740995,
            "t2_nvme_cold_fetches": {max_u64},
            "t2_queue_slack_skipped": {max_u64},
            "draft_accepted_tau_micro": 9007199254740993,
            "active_capsule_epoch": {hi_epoch},
            "ttft_us": {max_u64},
            "inter_burst_p50_us": 9007199254740997,
            "gpu_nvml_mw": 4294967295,
            "cpu_rapl_mw": 4294967295,
            "turn_gpu_nvml_uj": 18446744073709551614,
            "turn_cpu_rapl_uj": 1,
            "mesh_bind_scope": "authenticated_mesh"
        }}"#
    );
    // Reversed key order must produce byte-identical projection and digests.
    let json_b = format!(
        r#"{{
            "mesh_bind_scope": "authenticated_mesh",
            "turn_cpu_rapl_uj": 1,
            "turn_gpu_nvml_uj": 18446744073709551614,
            "cpu_rapl_mw": 4294967295,
            "gpu_nvml_mw": 4294967295,
            "inter_burst_p50_us": 9007199254740997,
            "ttft_us": {max_u64},
            "active_capsule_epoch": {hi_epoch},
            "draft_accepted_tau_micro": 9007199254740993,
            "t2_queue_slack_skipped": {max_u64},
            "t2_nvme_cold_fetches": {max_u64},
            "t1_ram_used_mib": 9007199254740995,
            "t0_vram_total_mib": 4096,
            "t0_vram_used_mib": 3473,
            "appliance_state": "serving"
        }}"#
    );

    let proj_a = FabricApp::project_edge_hud_json(json_a.as_bytes()).expect("lossless u64 decode");
    let proj_b = FabricApp::project_edge_hud_json(json_b.as_bytes()).expect("reordered decode");
    assert_eq!(proj_a, proj_b);
    assert_eq!(proj_a.active_capsule_epoch, 9_007_199_254_740_993);
    assert_eq!(proj_a.t1_ram_used_mib, 9_007_199_254_740_995);
    assert_eq!(proj_a.t2_nvme_cold_fetches, u64::MAX);
    assert_eq!(proj_a.t2_queue_slack_skipped, u64::MAX);
    assert_eq!(proj_a.t2_slack_skip_bps, 5_000);
    assert_eq!(proj_a.ttft_us, u64::MAX);
    assert_eq!(proj_a.inter_burst_p50_us, 9_007_199_254_740_997);
    assert_eq!(proj_a.total_power_mw, 2 * u64::from(u32::MAX));
    assert_eq!(proj_a.turn_total_energy_uj, u64::MAX);
    assert!(proj_a.hud_lines[0].contains("epoch=9007199254740993"));
    assert!(proj_a.hud_lines[3].contains("ttft_us=18446744073709551615"));
}

#[test]
fn hostile_json_cases_all_return_invalid_json_error() {
    let base = r#""appliance_state":"idle_parked","t0_vram_used_mib":0,"t0_vram_total_mib":4096,"t1_ram_used_mib":512,"t2_nvme_cold_fetches":0,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":0,"active_capsule_epoch":1,"ttft_us":0,"inter_burst_p50_us":0,"gpu_nvml_mw":4000,"cpu_rapl_mw":5000,"turn_gpu_nvml_uj":0,"turn_cpu_rapl_uj":0,"mesh_bind_scope":"loopback""#;

    let hostile_cases: Vec<(&str, String)> = vec![
        ("empty", String::new()),
        ("whitespace", "   \n\t ".to_owned()),
        ("top_level_null", "null".to_owned()),
        ("top_level_array", "[]".to_owned()),
        ("trailing_garbage", format!("{{{base}}} trailing")),
        (
            "null_field",
            format!(
                "{{{}}}",
                base.replace(r#""ttft_us":0"#, r#""ttft_us":null"#)
            ),
        ),
        (
            "negative_zero",
            format!(
                "{{{}}}",
                base.replace(r#""t0_vram_used_mib":0"#, r#""t0_vram_used_mib":-0"#)
            ),
        ),
        (
            "negative_zero_float",
            format!(
                "{{{}}}",
                base.replace(r#""t0_vram_used_mib":0"#, r#""t0_vram_used_mib":-0.0"#)
            ),
        ),
        (
            "negative_underflow_exp",
            format!(
                "{{{}}}",
                base.replace(r#""t0_vram_used_mib":0"#, r#""t0_vram_used_mib":-1e-400"#)
            ),
        ),
        (
            "negative_int",
            format!("{{{}}}", base.replace(r#""ttft_us":0"#, r#""ttft_us":-1"#)),
        ),
        (
            "positive_float",
            format!("{{{}}}", base.replace(r#""ttft_us":0"#, r#""ttft_us":0.0"#)),
        ),
        (
            "positive_exponent",
            format!("{{{}}}", base.replace(r#""ttft_us":0"#, r#""ttft_us":1e3"#)),
        ),
        (
            "leading_zero",
            format!("{{{}}}", base.replace(r#""ttft_us":0"#, r#""ttft_us":01"#)),
        ),
        (
            "u64_overflow_literal",
            format!(
                "{{{}}}",
                base.replace(r#""ttft_us":0"#, r#""ttft_us":18446744073709551616"#)
            ),
        ),
        (
            "u32_overflow_literal",
            format!(
                "{{{}}}",
                base.replace(r#""gpu_nvml_mw":4000"#, r#""gpu_nvml_mw":4294967296"#)
            ),
        ),
        ("unknown_key", format!("{{{base},\"extra_field\":1}}")),
        ("duplicate_key", format!("{{{base},\"ttft_us\":0}}")),
        (
            "escaped_duplicate_key",
            format!("{{{base},\"\\u0074tft_us\":0}}"),
        ),
        (
            "invalid_appliance_state",
            format!(
                "{{{}}}",
                base.replace(
                    r#""appliance_state":"idle_parked""#,
                    r#""appliance_state":"warming""#
                )
            ),
        ),
        (
            "invalid_mesh_bind_scope",
            format!(
                "{{{}}}",
                base.replace(
                    r#""mesh_bind_scope":"loopback""#,
                    r#""mesh_bind_scope":"public_lan""#
                )
            ),
        ),
        (
            "missing_required_field",
            r#"{"appliance_state":"idle_parked"}"#.to_owned(),
        ),
    ];

    for (label, payload) in hostile_cases {
        let err = FabricApp::project_edge_hud_json(payload.as_bytes())
            .expect_err(&format!("case `{label}` must be rejected"));
        assert!(
            err.is_json_syntax_error(),
            "case `{label}` must fail as InvalidJson, got {err:?}"
        );
    }

    // Invalid UTF-8 and oversized input (> MAX_EDGE_HUD_INPUT_BYTES)
    let err_utf8 = FabricApp::project_edge_hud_json(&[0xff, 0xfe]).unwrap_err();
    assert!(err_utf8.is_json_syntax_error());
    assert_eq!(err_utf8.code(), "invalid_utf8");

    let oversized = vec![b' '; MAX_EDGE_HUD_INPUT_BYTES + 1];
    let err_big = FabricApp::project_edge_hud_json(&oversized).unwrap_err();
    assert!(err_big.is_json_syntax_error());
    assert_eq!(err_big.code(), "input_too_large");
}
