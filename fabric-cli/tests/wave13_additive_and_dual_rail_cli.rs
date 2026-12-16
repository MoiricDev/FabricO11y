use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn fabric_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric")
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

/// Exact Wave 12 `g15_w12_4rung_ablation.json` receipts from `g15-01`.
fn wave12_g15_json() -> &'static [u8] {
    br#"[
      {"rung_id":0,"active_patterns":[],"raw_tok_s":46.091,"effective_tok_s":35.951,"mj_per_verified_task":86.784,"llc_load_misses":152918,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["SDD"],"raw_tok_s":46.624,"effective_tok_s":36.367,"mj_per_verified_task":85.792,"llc_load_misses":152918,"l1_icache_load_misses":11,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["LSF"],"raw_tok_s":52.195,"effective_tok_s":40.712,"mj_per_verified_task":76.636,"llc_load_misses":38565,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["RCL"],"raw_tok_s":46.627,"effective_tok_s":36.369,"mj_per_verified_task":85.788,"llc_load_misses":275852,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["HWW"],"raw_tok_s":46.854,"effective_tok_s":36.546,"mj_per_verified_task":85.372,"llc_load_misses":152918,"l1_icache_load_misses":6,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["COWS"],"raw_tok_s":46.087,"effective_tok_s":40.557,"mj_per_verified_task":76.930,"llc_load_misses":152918,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":72},
      {"rung_id":1,"active_patterns":["LAR"],"raw_tok_s":49.249,"effective_tok_s":39.399,"mj_per_verified_task":79.190,"llc_load_misses":152476,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":9999,"treewy_zero_copy_rollbacks":96},
      {"rung_id":2,"active_patterns":["LSF","LAR"],"raw_tok_s":59.109,"effective_tok_s":47.287,"mj_per_verified_task":65.980,"llc_load_misses":36989,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":9999,"treewy_zero_copy_rollbacks":96},
      {"rung_id":2,"active_patterns":["RCL","COWS"],"raw_tok_s":50.764,"effective_tok_s":44.672,"mj_per_verified_task":69.842,"llc_load_misses":151612,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":64},
      {"rung_id":2,"active_patterns":["RCL","LAR"],"raw_tok_s":48.204,"effective_tok_s":38.563,"mj_per_verified_task":80.907,"llc_load_misses":284120,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":9200,"treewy_zero_copy_rollbacks":96},
      {"rung_id":2,"active_patterns":["SDD","LAR"],"raw_tok_s":49.870,"effective_tok_s":39.896,"mj_per_verified_task":78.203,"llc_load_misses":152476,"l1_icache_load_misses":11,"cu_launch_count":1,"io_uring_overlap_bps":9999,"treewy_zero_copy_rollbacks":96},
      {"rung_id":2,"active_patterns":["SDD","HWW"],"raw_tok_s":47.405,"effective_tok_s":36.976,"mj_per_verified_task":84.380,"llc_load_misses":152918,"l1_icache_load_misses":6,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["LSF","RCL","COWS"],"raw_tok_s":58.268,"effective_tok_s":51.276,"mj_per_verified_task":60.847,"llc_load_misses":37259,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":64},
      {"rung_id":2,"active_patterns":["LSF","RCL","COWS","LAR"],"raw_tok_s":68.620,"effective_tok_s":61.758,"mj_per_verified_task":50.520,"llc_load_misses":36989,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":9999,"treewy_zero_copy_rollbacks":64},
      {"rung_id":3,"active_patterns":["SDD","LSF","RCL","HWW","COWS","LAR"],"raw_tok_s":71.592,"effective_tok_s":65.865,"mj_per_verified_task":47.370,"llc_load_misses":36989,"l1_icache_load_misses":6,"cu_launch_count":1,"io_uring_overlap_bps":9999,"treewy_zero_copy_rollbacks":64}
    ]"#
}

fn live_dual_rail_json() -> &'static [u8] {
    br#"[
      {"rung_id":0,"active_patterns":[],"raw_tok_s":46.0,"effective_tok_s":35.0,"mj_per_verified_task":88.0,"gpu_nvml_uj_per_task":60000,"cpu_rapl_uj_per_task":28000,"llc_load_misses":150000,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["SDD"],"raw_tok_s":50.0,"effective_tok_s":40.0,"mj_per_verified_task":76.0,"gpu_nvml_uj_per_task":50000,"cpu_rapl_uj_per_task":26000,"llc_load_misses":145000,"l1_icache_load_misses":11,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["LSF"],"raw_tok_s":54.0,"effective_tok_s":45.0,"mj_per_verified_task":74.0,"gpu_nvml_uj_per_task":52000,"cpu_rapl_uj_per_task":22000,"llc_load_misses":40000,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":2,"active_patterns":["SDD","LSF"],"raw_tok_s":66.0,"effective_tok_s":55.0,"mj_per_verified_task":52.0,"gpu_nvml_uj_per_task":36000,"cpu_rapl_uj_per_task":16000,"llc_load_misses":35000,"l1_icache_load_misses":11,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96}
    ]"#
}

fn synthetic_constant_watt_dual_rail_json() -> &'static [u8] {
    br#"[
      {"rung_id":0,"active_patterns":[],"raw_tok_s":46.091,"effective_tok_s":35.951,"mj_per_verified_task":86.784,"gpu_nvml_uj_per_task":60000,"cpu_rapl_uj_per_task":26784,"llc_load_misses":152918,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["LSF"],"raw_tok_s":52.195,"effective_tok_s":40.712,"mj_per_verified_task":76.636,"gpu_nvml_uj_per_task":52000,"cpu_rapl_uj_per_task":24636,"llc_load_misses":38565,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":96},
      {"rung_id":1,"active_patterns":["LAR"],"raw_tok_s":49.249,"effective_tok_s":39.399,"mj_per_verified_task":79.190,"gpu_nvml_uj_per_task":55000,"cpu_rapl_uj_per_task":24190,"llc_load_misses":152476,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":9999,"treewy_zero_copy_rollbacks":96},
      {"rung_id":2,"active_patterns":["LSF","LAR"],"raw_tok_s":59.109,"effective_tok_s":47.287,"mj_per_verified_task":65.980,"gpu_nvml_uj_per_task":45000,"cpu_rapl_uj_per_task":20980,"llc_load_misses":36989,"l1_icache_load_misses":11,"cu_launch_count":300,"io_uring_overlap_bps":9999,"treewy_zero_copy_rollbacks":96}
    ]"#
}

#[test]
fn default_cli_analyze_interference_uses_additive_ns_and_50_bps_to_debias_wave12_receipts() {
    let out = run_with_stdin_epipe_safe(
        &["analyze-interference", "--input", "-", "--format", "json"],
        wave12_g15_json(),
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty(), "expected 0 B stderr");

    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["schema_version"], "fabric.cli.v1");
    assert_eq!(parsed["command"], "analyze-interference");
    assert_eq!(parsed["data"]["ok"], true);
    let matrix = &parsed["data"]["matrix"];
    assert_eq!(matrix["coordinate"], "additive_effective_ns_per_tok");
    assert_eq!(matrix["additive_band_bps"], 50);
    assert_eq!(matrix["unpinned_power_verified"], false);
    assert_eq!(matrix["additive_pairs"], 2);
    assert_eq!(matrix["constructive_pairs"], 2);
    assert_eq!(matrix["destructive_pairs"], 1);

    let pairs = matrix["pairs"].as_array().expect("pairs array");
    let class_of = |a: &str, b: &str| {
        pairs
            .iter()
            .find(|p| p["pattern_a"] == a && p["pattern_b"] == b)
            .unwrap_or_else(|| panic!("missing pair ({a}, {b})"))
    };

    assert_eq!(class_of("SDD", "HWW")["overall_classification"], "additive");
    assert_eq!(class_of("SDD", "HWW")["delta_log_bps"], 2);
    assert_eq!(class_of("SDD", "LAR")["overall_classification"], "additive");
    assert_eq!(class_of("SDD", "LAR")["delta_log_bps"], 10);
    assert_eq!(
        class_of("LSF", "LAR")["overall_classification"],
        "constructive"
    );
    assert_eq!(class_of("LSF", "LAR")["delta_log_bps"], 581);
    assert_eq!(class_of("LSF", "LAR")["sigma_bps"], 1725);
    assert_eq!(
        class_of("RCL", "COWS")["overall_classification"],
        "constructive"
    );
    assert_eq!(class_of("RCL", "COWS")["delta_log_bps"], 851);
    assert_eq!(class_of("RCL", "COWS")["sigma_bps"], 5610);
    assert_eq!(
        class_of("RCL", "LAR")["overall_classification"],
        "destructive"
    );
    assert_eq!(class_of("RCL", "LAR")["delta_log_bps"], -330);
    assert_eq!(class_of("RCL", "LAR")["sigma_bps"], -3159);
}

#[test]
fn cli_supports_dual_rail_uj_and_rejects_missing_or_constant_watt_power_with_exit_3() {
    // 1. Live unpinned dual-rail NVML + RAPL passes --coordinate dual-rail-uj --require-live-joules.
    let ok_out = run_with_stdin_epipe_safe(
        &[
            "analyze-interference",
            "--input",
            "-",
            "--format",
            "json",
            "--coordinate",
            "dual-rail-uj",
            "--require-live-joules",
        ],
        live_dual_rail_json(),
    );
    assert_eq!(
        ok_out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr)
    );
    assert!(ok_out.stderr.is_empty(), "expected 0 B stderr");
    let ok_json: serde_json::Value = serde_json::from_slice(&ok_out.stdout).unwrap();
    assert_eq!(ok_json["data"]["ok"], true);
    assert_eq!(
        ok_json["data"]["matrix"]["coordinate"],
        "dual_rail_silicon_uj_per_task"
    );
    assert_eq!(ok_json["data"]["matrix"]["unpinned_power_verified"], true);
    assert_eq!(
        ok_json["data"]["matrix"]["pairs"][0]["overall_classification"],
        "constructive"
    );
    assert_eq!(ok_json["data"]["matrix"]["pairs"][0]["delta_ab"], -10000);

    // 2. Missing dual-rail fields rejected with exit 3 + 0 B stderr when --require-live-joules is set.
    let miss_out = run_with_stdin_epipe_safe(
        &[
            "analyze-interference",
            "--input",
            "-",
            "--format",
            "json",
            "--require-live-joules",
        ],
        wave12_g15_json(),
    );
    assert_eq!(miss_out.status.code(), Some(3));
    assert!(miss_out.stderr.is_empty(), "expected 0 B stderr");
    let miss_json: serde_json::Value = serde_json::from_slice(&miss_out.stdout).unwrap();
    assert_eq!(miss_json["data"]["ok"], false);
    assert_eq!(miss_json["data"]["error_code"], "missing_dual_rail_joules");

    // 3. Synthetic constant-Watt 3.120 W power rejected with exit 3 + 0 B stderr.
    let const_out = run_with_stdin_epipe_safe(
        &[
            "analyze-interference",
            "--input",
            "-",
            "--format",
            "json",
            "--coordinate",
            "dual-rail-uj",
            "--require-live-joules",
        ],
        synthetic_constant_watt_dual_rail_json(),
    );
    assert_eq!(const_out.status.code(), Some(3));
    assert!(const_out.stderr.is_empty(), "expected 0 B stderr");
    let const_json: serde_json::Value = serde_json::from_slice(&const_out.stdout).unwrap();
    assert_eq!(const_json["data"]["ok"], false);
    assert_eq!(const_json["data"]["error_code"], "synthetic_constant_power");

    // 4. Zero throughput rate fails closed under default additive-ns coordinate with exit 3 + 0 B stderr.
    let zero_rate = br#"[
      {"rung_id":0,"active_patterns":[],"raw_tok_s":10.0,"effective_tok_s":0.0,"mj_per_verified_task":10.0,"llc_load_misses":10,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":0},
      {"rung_id":1,"active_patterns":["SDD"],"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":10.0,"llc_load_misses":10,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":0},
      {"rung_id":1,"active_patterns":["LSF"],"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":10.0,"llc_load_misses":10,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":0},
      {"rung_id":2,"active_patterns":["SDD","LSF"],"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":10.0,"llc_load_misses":10,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":0}
    ]"#;
    let zero_out = run_with_stdin_epipe_safe(
        &["analyze-interference", "--input", "-", "--format", "json"],
        zero_rate,
    );
    assert_eq!(zero_out.status.code(), Some(3));
    assert!(zero_out.stderr.is_empty(), "expected 0 B stderr");
    let zero_json: serde_json::Value = serde_json::from_slice(&zero_out.stdout).unwrap();
    assert_eq!(zero_json["data"]["ok"], false);
    assert_eq!(zero_json["data"]["error_code"], "zero_throughput_rate");
}

#[test]
fn input_symlink_refused_with_o_nofollow_and_zero_stdout() {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|p| !p.starts_with("/tmp") && !p.starts_with("/dev/shm"))
        .unwrap_or_else(|| PathBuf::from("/data/tmp"));
    let dir = base.join(format!("fabric-w13-symlink-in-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir under /data/tmp");

    let target = dir.join("real.json");
    let link = dir.join("in-link.json");
    std::fs::write(&target, live_dual_rail_json()).expect("write input");
    std::os::unix::fs::symlink(&target, &link).expect("create symlink");
    let link_str = link.to_str().unwrap();

    let out = Command::new(fabric_bin())
        .args([
            "analyze-interference",
            "--input",
            link_str,
            "--format",
            "json",
        ])
        .output()
        .expect("run fabric");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty(), "expected 0 B stdout on I/O refusal");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hostile_null_dual_rail_keys_and_negative_zero_underflow_fail_closed() {
    // Explicit null on optional dual-rail keys or request metadata must fail closed with exit 2.
    let null_cases: &[(&str, &[u8])] = &[
        (
            "null_gpu_nvml",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0,"gpu_nvml_uj_per_task":null}"#,
        ),
        (
            "null_cpu_rapl",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0,"cpu_rapl_uj_per_task":null}"#,
        ),
        (
            "null_coordinate_wrapper",
            br#"{"records":[],"coordinate":null}"#,
        ),
        (
            "null_require_live_joules_wrapper",
            br#"{"records":[],"require_live_joules":null}"#,
        ),
    ];
    for (label, payload) in null_cases {
        let subcmd = if label.ends_with("_wrapper") {
            "analyze-interference"
        } else {
            "ingest-ablation"
        };
        let out = run_with_stdin_epipe_safe(&[subcmd, "--input", "-", "--format", "json"], payload);
        assert_eq!(
            out.status.code(),
            Some(2),
            "case `{label}` must exit 2, got {:?} stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty(), "case `{label}` expected 0 B stdout");
    }

    // Float underflow to IEEE-754 -0.0 (-1e-400) must be rejected as negative_metric (exit 3, 0 B stderr).
    let underflow = br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":0,"treewy_zero_copy_rollbacks":0,"raw_tok_s":-1e-400,"effective_tok_s":0.0,"mj_per_verified_task":1.0}"#;
    let out = run_with_stdin_epipe_safe(
        &["ingest-ablation", "--input", "-", "--format", "json"],
        underflow,
    );
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stderr.is_empty());
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["data"]["ok"], false);
    assert_eq!(parsed["data"]["error_code"], "negative_metric");
}
