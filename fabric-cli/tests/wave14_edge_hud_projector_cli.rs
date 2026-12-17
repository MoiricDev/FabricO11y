use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn fabric_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric")
}

fn non_tmp_scratch_dir(name: &str) -> PathBuf {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|p| !p.starts_with("/tmp") && !p.starts_with("/dev/shm"))
        .unwrap_or_else(|| PathBuf::from("/data/tmp"));
    let dir = base.join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test scratch dir under /data/tmp");
    dir
}

fn run_with_stdin_epipe_safe(args: &[&str], stdin_bytes: &[u8]) -> Output {
    let mut child = Command::new(fabric_bin())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn fabric");
    let writer = child.stdin.take().map(|mut stdin| {
        let payload = stdin_bytes.to_vec();
        std::thread::spawn(move || {
            if let Err(err) = stdin.write_all(&payload)
                && err.kind() != ErrorKind::BrokenPipe
            {
                panic!("unexpected stdin write error: {err}");
            }
            if let Err(err) = stdin.flush()
                && err.kind() != ErrorKind::BrokenPipe
            {
                panic!("unexpected stdin flush error: {err}");
            }
        })
    });
    let output = child.wait_with_output().expect("wait fabric");
    if let Some(handle) = writer {
        handle.join().expect("stdin writer thread");
    }
    output
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn valid_serving_json() -> &'static [u8] {
    br#"{
        "appliance_state": "serving",
        "t0_vram_used_mib": 3473,
        "t0_vram_total_mib": 4096,
        "t1_ram_used_mib": 1840,
        "t2_nvme_cold_fetches": 12,
        "t2_queue_slack_skipped": 8,
        "draft_accepted_tau_micro": 2750000,
        "active_capsule_epoch": 9007199254740993,
        "ttft_us": 42500,
        "inter_burst_p50_us": 18200,
        "gpu_nvml_mw": 18500,
        "cpu_rapl_mw": 12400,
        "turn_gpu_nvml_uj": 92000,
        "turn_cpu_rapl_uj": 61000,
        "mesh_bind_scope": "authenticated_mesh"
    }"#
}

fn valid_idle_parked_json() -> &'static [u8] {
    br#"{
        "appliance_state": "idle_parked",
        "t0_vram_used_mib": 0,
        "t0_vram_total_mib": 4096,
        "t1_ram_used_mib": 512,
        "t2_nvme_cold_fetches": 0,
        "t2_queue_slack_skipped": 0,
        "draft_accepted_tau_micro": 0,
        "active_capsule_epoch": 42,
        "ttft_us": 0,
        "inter_burst_p50_us": 0,
        "gpu_nvml_mw": 4200,
        "cpu_rapl_mw": 6100,
        "turn_gpu_nvml_uj": 0,
        "turn_cpu_rapl_uj": 0,
        "mesh_bind_scope": "loopback"
    }"#
}

#[test]
fn project_edge_hud_emits_canonical_json_ndjson_and_hud_with_verified_sha256_and_zero_stderr() {
    let json_out = run_with_stdin_epipe_safe(
        &["project-edge-hud", "--input", "-", "--format", "json"],
        valid_serving_json(),
    );
    assert_eq!(
        json_out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&json_out.stdout),
        String::from_utf8_lossy(&json_out.stderr)
    );
    assert!(json_out.stderr.is_empty(), "expected 0 B stderr");

    let parsed: serde_json::Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    assert_eq!(parsed["schema_version"], "fabric.cli.v1");
    assert_eq!(parsed["command"], "project-edge-hud");
    assert_eq!(parsed["data"]["ok"], true);
    let proj = &parsed["data"]["projection"];
    assert_eq!(proj["appliance_state"], "serving");
    assert_eq!(proj["mesh_bind_scope"], "authenticated_mesh");
    assert_eq!(proj["active_capsule_epoch"], 9_007_199_254_740_993u64);
    assert_eq!(proj["t0_vram_free_mib"], 623);
    assert_eq!(proj["t2_slack_skip_bps"], 4_000);
    assert_eq!(proj["total_power_mw"], 30_900);
    assert_eq!(proj["turn_total_energy_uj"], 153_000);
    assert_eq!(proj["dual_rail_energy_verified"], true);
    assert_eq!(proj["vram_reserve_verified"], true);

    let proj_sha = proj["projection_sha256"].as_str().unwrap();
    let hud_sha = proj["hud_text_sha256"].as_str().unwrap();
    assert_eq!(proj_sha.len(), 64);
    assert_eq!(hud_sha.len(), 64);

    // Compact deterministic multi-line HUD output matches JSON hud_lines and hud_text_sha256.
    let hud_out = run_with_stdin_epipe_safe(
        &["project-edge-hud", "--input", "-", "--format", "hud"],
        valid_serving_json(),
    );
    assert_eq!(hud_out.status.code(), Some(0));
    assert!(hud_out.stderr.is_empty(), "expected 0 B stderr");
    assert_eq!(
        hex_sha256(&hud_out.stdout),
        hud_sha,
        "independent SHA-256 of --format hud stdout must equal projection.hud_text_sha256"
    );
    let hud_str = std::str::from_utf8(&hud_out.stdout).unwrap();
    let expected_hud_lines: Vec<String> = proj["hud_lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(hud_str, format!("{}\n", expected_hud_lines.join("\n")));
    assert!(hud_str.contains("epoch=9007199254740993"));
    assert!(hud_str.contains(&format!("SHA256   | {proj_sha}")));

    // NDJSON mode emits single-line canonical envelope.
    let ndjson_out = run_with_stdin_epipe_safe(
        &["project-edge-hud", "--input", "-", "--format", "ndjson"],
        valid_idle_parked_json(),
    );
    assert_eq!(ndjson_out.status.code(), Some(0));
    assert!(ndjson_out.stderr.is_empty());
    let line = std::str::from_utf8(&ndjson_out.stdout).unwrap().trim();
    assert!(!line.contains('\n'), "NDJSON output must be single-line");
    let nd_val: serde_json::Value = serde_json::from_str(line).expect("valid NDJSON");
    assert_eq!(nd_val["data"]["ok"], true);
    assert_eq!(
        nd_val["data"]["projection"]["appliance_state"],
        "idle_parked"
    );
    assert_eq!(nd_val["data"]["projection"]["t0_vram_used_mib"], 0);
}

#[test]
fn project_edge_hud_regular_file_input_and_output_writes_exact_hud_bytes() {
    let dir = non_tmp_scratch_dir("fabric-w14-hud-files");
    let in_path = dir.join("session.json");
    let out_path = dir.join("live-status.txt");
    std::fs::write(&in_path, valid_serving_json()).expect("write input");

    let out = Command::new(fabric_bin())
        .args([
            "project-edge-hud",
            "--input",
            in_path.to_str().unwrap(),
            "--output",
            out_path.to_str().unwrap(),
            "--format",
            "hud",
        ])
        .output()
        .expect("run fabric");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "expected 0 B stdout when writing --output"
    );
    assert!(out.stderr.is_empty(), "expected 0 B stderr");

    let file_bytes = std::fs::read(&out_path).expect("read live-status.txt");
    let file_str = std::str::from_utf8(&file_bytes).unwrap();
    assert!(file_str.starts_with("EDGE HUD | state=serving"));
    assert!(file_str.contains("SHA256   | "));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fail_closed_domain_invariants_exit_3_with_zero_stderr() {
    let domain_cases: &[(&str, &[u8], &str)] = &[
        (
            "idle_parked_vram_nonzero",
            br#"{"appliance_state":"idle_parked","t0_vram_used_mib":309,"t0_vram_total_mib":4096,"t1_ram_used_mib":512,"t2_nvme_cold_fetches":0,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":0,"active_capsule_epoch":1,"ttft_us":0,"inter_burst_p50_us":0,"gpu_nvml_mw":4000,"cpu_rapl_mw":5000,"turn_gpu_nvml_uj":0,"turn_cpu_rapl_uj":0,"mesh_bind_scope":"loopback"}"#,
            "idle_parked_vram_nonzero",
        ),
        (
            "vram_reserve_below_floor",
            br#"{"appliance_state":"serving","t0_vram_used_mib":3841,"t0_vram_total_mib":4096,"t1_ram_used_mib":1000,"t2_nvme_cold_fetches":1,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":1000000,"active_capsule_epoch":1,"ttft_us":1000,"inter_burst_p50_us":500,"gpu_nvml_mw":15000,"cpu_rapl_mw":10000,"turn_gpu_nvml_uj":10,"turn_cpu_rapl_uj":10,"mesh_bind_scope":"loopback"}"#,
            "vram_reserve_below_floor",
        ),
        (
            "vram_used_exceeds_total",
            br#"{"appliance_state":"serving","t0_vram_used_mib":4097,"t0_vram_total_mib":4096,"t1_ram_used_mib":1000,"t2_nvme_cold_fetches":1,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":1000000,"active_capsule_epoch":1,"ttft_us":1000,"inter_burst_p50_us":500,"gpu_nvml_mw":15000,"cpu_rapl_mw":10000,"turn_gpu_nvml_uj":10,"turn_cpu_rapl_uj":10,"mesh_bind_scope":"loopback"}"#,
            "vram_used_exceeds_total",
        ),
        (
            "serving_zero_gpu_energy",
            br#"{"appliance_state":"serving","t0_vram_used_mib":3000,"t0_vram_total_mib":4096,"t1_ram_used_mib":1000,"t2_nvme_cold_fetches":1,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":1500000,"active_capsule_epoch":1,"ttft_us":1000,"inter_burst_p50_us":500,"gpu_nvml_mw":15000,"cpu_rapl_mw":10000,"turn_gpu_nvml_uj":0,"turn_cpu_rapl_uj":5000,"mesh_bind_scope":"authenticated_mesh"}"#,
            "serving_zero_dual_rail_energy",
        ),
        (
            "serving_zero_cpu_energy",
            br#"{"appliance_state":"serving","t0_vram_used_mib":3000,"t0_vram_total_mib":4096,"t1_ram_used_mib":1000,"t2_nvme_cold_fetches":1,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":1500000,"active_capsule_epoch":1,"ttft_us":1000,"inter_burst_p50_us":500,"gpu_nvml_mw":15000,"cpu_rapl_mw":10000,"turn_gpu_nvml_uj":5000,"turn_cpu_rapl_uj":0,"mesh_bind_scope":"authenticated_mesh"}"#,
            "serving_zero_dual_rail_energy",
        ),
        (
            "draft_tau_below_unity",
            br#"{"appliance_state":"serving","t0_vram_used_mib":3000,"t0_vram_total_mib":4096,"t1_ram_used_mib":1000,"t2_nvme_cold_fetches":1,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":999999,"active_capsule_epoch":1,"ttft_us":1000,"inter_burst_p50_us":500,"gpu_nvml_mw":15000,"cpu_rapl_mw":10000,"turn_gpu_nvml_uj":5000,"turn_cpu_rapl_uj":5000,"mesh_bind_scope":"authenticated_mesh"}"#,
            "draft_tau_below_unity",
        ),
        (
            "turn_energy_u64_overflow",
            br#"{"appliance_state":"serving","t0_vram_used_mib":3000,"t0_vram_total_mib":4096,"t1_ram_used_mib":1000,"t2_nvme_cold_fetches":1,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":1500000,"active_capsule_epoch":1,"ttft_us":1000,"inter_burst_p50_us":500,"gpu_nvml_mw":15000,"cpu_rapl_mw":10000,"turn_gpu_nvml_uj":18446744073709551615,"turn_cpu_rapl_uj":1,"mesh_bind_scope":"authenticated_mesh"}"#,
            "arithmetic_overflow",
        ),
    ];

    for (label, payload, expected_code) in domain_cases {
        let out = run_with_stdin_epipe_safe(
            &["project-edge-hud", "--input", "-", "--format", "json"],
            payload,
        );
        assert_eq!(
            out.status.code(),
            Some(3),
            "case `{label}` expected exit 3, got {:?} stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stderr.is_empty(),
            "case `{label}` expected 0 B stderr, got: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let parsed: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("structured exit-3 JSON");
        assert_eq!(parsed["schema_version"], "fabric.cli.v1");
        assert_eq!(parsed["command"], "project-edge-hud");
        assert_eq!(parsed["data"]["ok"], false);
        assert_eq!(parsed["data"]["error_code"], *expected_code);

        // Also check --format hud emits deterministic rejection with exit 3 and 0 B stderr.
        let hud_out = run_with_stdin_epipe_safe(
            &["project-edge-hud", "--input", "-", "--format", "hud"],
            payload,
        );
        assert_eq!(hud_out.status.code(), Some(3));
        assert!(hud_out.stderr.is_empty());
        let hud_text = std::str::from_utf8(&hud_out.stdout).unwrap();
        assert!(hud_text.starts_with(&format!("ok=false error_code={expected_code} ")));
    }
}

#[test]
fn hostile_json_and_oversized_input_reject_with_exit_2_and_zero_stdout() {
    let base = r#""appliance_state":"idle_parked","t0_vram_used_mib":0,"t0_vram_total_mib":4096,"t1_ram_used_mib":512,"t2_nvme_cold_fetches":0,"t2_queue_slack_skipped":0,"draft_accepted_tau_micro":0,"active_capsule_epoch":1,"ttft_us":0,"inter_burst_p50_us":0,"gpu_nvml_mw":4000,"cpu_rapl_mw":5000,"turn_gpu_nvml_uj":0,"turn_cpu_rapl_uj":0,"mesh_bind_scope":"loopback""#;
    let cases: Vec<(&str, String)> = vec![
        ("empty", String::new()),
        (
            "null_scalar",
            format!(
                "{{{}}}",
                base.replace(r#""ttft_us":0"#, r#""ttft_us":null"#)
            ),
        ),
        (
            "neg_zero",
            format!(
                "{{{}}}",
                base.replace(r#""t0_vram_used_mib":0"#, r#""t0_vram_used_mib":-0"#)
            ),
        ),
        (
            "neg_zero_float",
            format!(
                "{{{}}}",
                base.replace(r#""t0_vram_used_mib":0"#, r#""t0_vram_used_mib":-0.0"#)
            ),
        ),
        (
            "neg_underflow",
            format!(
                "{{{}}}",
                base.replace(r#""t0_vram_used_mib":0"#, r#""t0_vram_used_mib":-1e-400"#)
            ),
        ),
        ("unknown_key", format!("{{{base},\"bogus\":1}}")),
        ("duplicate_key", format!("{{{base},\"ttft_us\":0}}")),
        ("escaped_dup_key", format!("{{{base},\"\\u0074tft_us\":0}}")),
        ("trailing_garbage", format!("{{{base}}} junk")),
    ];

    for (label, payload) in cases {
        let out = run_with_stdin_epipe_safe(
            &["project-edge-hud", "--input", "-", "--format", "json"],
            payload.as_bytes(),
        );
        assert_eq!(
            out.status.code(),
            Some(2),
            "case `{label}` expected exit 2, got {:?} stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty(), "case `{label}` expected 0 B stdout");
    }

    // Oversized input (> 64 KiB) rejected EPIPE-safely with exit 2 and 0 B stdout.
    let oversized = vec![b' '; 100_000];
    let out = run_with_stdin_epipe_safe(
        &["project-edge-hud", "--input", "-", "--format", "json"],
        &oversized,
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn strict_cli_flags_reject_duplicates_dangling_double_dash_and_conflicts_with_exit_2() {
    let cases: &[&[&str]] = &[
        &["project-edge-hud", "--bogus-flag"],
        &["project-edge-hud", "--inpt", "-"],
        &["project-edge-hud", "--input"],
        &["project-edge-hud", "--output"],
        &["project-edge-hud", "--format"],
        &["project-edge-hud", "--input", "", "--format", "json"],
        &["project-edge-hud", "--output", "", "--format", "json"],
        &["project-edge-hud", "--input", "--", "--format", "json"],
        &["project-edge-hud", "--input=--", "--format", "json"],
        &["project-edge-hud", "--output=--", "--format", "json"],
        &["project-edge-hud", "--input", "-", "--"],
        &["project-edge-hud", "--"],
        &["project-edge-hud", "--", "--input", "-"],
        &["project-edge-hud", "--input", "-", "--input", "-"],
        &["project-edge-hud", "--output", "-", "--output", "-"],
        &["project-edge-hud", "--format", "json", "--format", "hud"],
        &["project-edge-hud", "--json", "--json", "--input", "-"],
        &["project-edge-hud", "--table", "--table", "--input", "-"],
        &["project-edge-hud", "--json", "--format", "hud"],
        &["project-edge-hud", "--json", "--format", "ndjson"],
        &["project-edge-hud", "--json", "--format", "text"],
        &["project-edge-hud", "--table", "--format", "json"],
        &["project-edge-hud", "--table", "--format", "ndjson"],
        &["project-edge-hud", "--arrow", "--input", "-"],
        &["project-edge-hud", "--format", "xml"],
        &[
            "project-edge-hud",
            "--input",
            "/data/tmp/same.json",
            "--output",
            "/data/tmp/same.json",
            "--format",
            "hud",
        ],
        &[
            "project-edge-hud",
            "--input",
            "-",
            "--appliance-state",
            "serving",
        ],
    ];

    for args in cases {
        let out = run_with_stdin_epipe_safe(args, valid_serving_json());
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for args {args:?}, got {:?} stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stdout.is_empty(),
            "expected 0 B stdout on exit 2 for args {args:?}, got: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn o_nofollow_refuses_symlinks_and_non_regular_files_for_input_and_output() {
    let dir = non_tmp_scratch_dir("fabric-w14-nofollow");
    let real_in = dir.join("real.json");
    let link_in = dir.join("in-link.json");
    let sentinel_out = dir.join("sentinel.txt");
    let link_out = dir.join("out-link.txt");
    let subdir = dir.join("subdir");

    std::fs::write(&real_in, valid_serving_json()).expect("write real input");
    std::os::unix::fs::symlink(&real_in, &link_in).expect("create input symlink");
    std::fs::write(&sentinel_out, b"DO_NOT_OVERWRITE").expect("write sentinel");
    std::os::unix::fs::symlink(&sentinel_out, &link_out).expect("create output symlink");
    std::fs::create_dir(&subdir).expect("create subdir");

    // 1. Symlink --input refused with exit 1, 0 B stdout.
    let out_in_link = Command::new(fabric_bin())
        .args([
            "project-edge-hud",
            "--input",
            link_in.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run fabric");
    assert_eq!(out_in_link.status.code(), Some(1));
    assert!(out_in_link.stdout.is_empty());

    // 2. Directory --input refused with exit 1, 0 B stdout.
    let out_in_dir = Command::new(fabric_bin())
        .args([
            "project-edge-hud",
            "--input",
            subdir.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run fabric");
    assert_eq!(out_in_dir.status.code(), Some(1));
    assert!(out_in_dir.stdout.is_empty());

    // 3. Symlink --output refused with exit 1, 0 B stdout, sentinel untouched.
    let out_link = run_with_stdin_epipe_safe(
        &[
            "project-edge-hud",
            "--input",
            "-",
            "--output",
            link_out.to_str().unwrap(),
            "--format",
            "hud",
        ],
        valid_serving_json(),
    );
    assert_eq!(out_link.status.code(), Some(1));
    assert!(out_link.stdout.is_empty());
    assert_eq!(
        std::fs::read(&sentinel_out).expect("read sentinel"),
        b"DO_NOT_OVERWRITE",
        "symlink target must never be overwritten"
    );

    // 4. Dangling symlink --output refused with exit 1, 0 B stdout, target never created.
    let nonexistent = dir.join("never-created.txt");
    let dangling_out = dir.join("dangling-out.txt");
    std::os::unix::fs::symlink(&nonexistent, &dangling_out).expect("create dangling symlink");
    let out_dangling = run_with_stdin_epipe_safe(
        &[
            "project-edge-hud",
            "--input",
            "-",
            "--output",
            dangling_out.to_str().unwrap(),
            "--format",
            "hud",
        ],
        valid_serving_json(),
    );
    assert_eq!(out_dangling.status.code(), Some(1));
    assert!(out_dangling.stdout.is_empty());
    assert!(
        !nonexistent.exists(),
        "dangling symlink target must never be created"
    );

    // 5. Directory --output refused with exit 1, 0 B stdout.
    let out_dir = run_with_stdin_epipe_safe(
        &[
            "project-edge-hud",
            "--input",
            "-",
            "--output",
            subdir.to_str().unwrap(),
            "--format",
            "hud",
        ],
        valid_serving_json(),
    );
    assert_eq!(out_dir.status.code(), Some(1));
    assert!(out_dir.stdout.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}
