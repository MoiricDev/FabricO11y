use std::collections::BTreeMap;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn fabric_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric")
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

/// EPIPE-tolerant threaded stdin test helper: writes on a dedicated thread so
/// large (> 64 KiB) payloads cannot deadlock against early child exit or pipe
/// backpressure, tolerating `ErrorKind::BrokenPipe`.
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

fn valid_ablation_record_json() -> &'static [u8] {
    br#"{
        "rung_id": 2,
        "active_patterns": ["LAR", "SDD"],
        "llc_load_misses": 5500,
        "l1_icache_load_misses": 1800,
        "cu_launch_count": 700,
        "io_uring_overlap_bps": 7500,
        "treewy_zero_copy_rollbacks": 12,
        "raw_tok_s": 125.5,
        "effective_tok_s": 100.4,
        "mj_per_verified_task": 42.25
    }"#
}

fn four_rung_interference_json() -> &'static [u8] {
    br#"[
        {
            "rung_id": 0,
            "active_patterns": [],
            "llc_load_misses": 10000,
            "l1_icache_load_misses": 2000,
            "cu_launch_count": 1000,
            "io_uring_overlap_bps": 4000,
            "treewy_zero_copy_rollbacks": 100,
            "raw_tok_s": 120.0,
            "effective_tok_s": 100.0,
            "mj_per_verified_task": 50.0
        },
        {
            "rung_id": 1,
            "active_patterns": ["SDD"],
            "llc_load_misses": 8000,
            "l1_icache_load_misses": 1900,
            "cu_launch_count": 800,
            "io_uring_overlap_bps": 5000,
            "treewy_zero_copy_rollbacks": 90,
            "raw_tok_s": 140.0,
            "effective_tok_s": 120.0,
            "mj_per_verified_task": 45.0
        },
        {
            "rung_id": 1,
            "active_patterns": ["LSF"],
            "llc_load_misses": 8500,
            "l1_icache_load_misses": 1950,
            "cu_launch_count": 950,
            "io_uring_overlap_bps": 5500,
            "treewy_zero_copy_rollbacks": 95,
            "raw_tok_s": 135.0,
            "effective_tok_s": 115.0,
            "mj_per_verified_task": 46.0
        },
        {
            "rung_id": 1,
            "active_patterns": ["HWW"],
            "llc_load_misses": 9500,
            "l1_icache_load_misses": 2500,
            "cu_launch_count": 900,
            "io_uring_overlap_bps": 4200,
            "treewy_zero_copy_rollbacks": 98,
            "raw_tok_s": 130.0,
            "effective_tok_s": 110.0,
            "mj_per_verified_task": 48.0
        },
        {
            "rung_id": 2,
            "active_patterns": ["LSF", "SDD"],
            "llc_load_misses": 5500,
            "l1_icache_load_misses": 1800,
            "cu_launch_count": 700,
            "io_uring_overlap_bps": 7500,
            "treewy_zero_copy_rollbacks": 80,
            "raw_tok_s": 170.0,
            "effective_tok_s": 150.0,
            "mj_per_verified_task": 36.0
        },
        {
            "rung_id": 2,
            "active_patterns": ["HWW", "SDD"],
            "llc_load_misses": 7500,
            "l1_icache_load_misses": 2400,
            "cu_launch_count": 700,
            "io_uring_overlap_bps": 5200,
            "treewy_zero_copy_rollbacks": 88,
            "raw_tok_s": 150.0,
            "effective_tok_s": 130.0,
            "mj_per_verified_task": 43.0
        },
        {
            "rung_id": 2,
            "active_patterns": ["LSF", "HWW"],
            "llc_load_misses": 9500,
            "l1_icache_load_misses": 3450,
            "cu_launch_count": 950,
            "io_uring_overlap_bps": 5200,
            "treewy_zero_copy_rollbacks": 103,
            "raw_tok_s": 125.0,
            "effective_tok_s": 105.0,
            "mj_per_verified_task": 54.0
        }
    ]"#
}

#[test]
fn capabilities_format_json_matches_15_of_15_capabilities_with_zero_stderr() {
    let toml_raw =
        std::fs::read_to_string(repo_root().join("docs/architecture/capabilities.toml")).unwrap();
    let toml_val: toml::Value = toml::from_str(&toml_raw).unwrap();
    let caps_table = toml_val["capabilities"].as_table().unwrap();
    let mut expected = BTreeMap::new();
    for (id, entry) in caps_table {
        if entry["status"].as_str() == Some("active") {
            expected.insert(
                id.clone(),
                (
                    entry["api_surface"].as_str().unwrap().to_owned(),
                    entry["cli_command"].as_str().unwrap().to_owned(),
                ),
            );
        }
    }
    assert_eq!(
        expected.len(),
        15,
        "expected 15 active capabilities in TOML"
    );

    let out = Command::new(fabric_bin())
        .args(["capabilities", "--format", "json"])
        .output()
        .expect("run fabric capabilities --format json");
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stderr.is_empty(),
        "expected 0 B stderr, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["schema_version"], "fabric.cli.v1");
    assert_eq!(parsed["command"], "capabilities");
    assert_eq!(parsed["data"]["count"], 15);
    let reported = parsed["data"]["capabilities"].as_array().unwrap();
    assert_eq!(reported.len(), 15);
    for item in reported {
        let id = item["id"].as_str().unwrap();
        let (exp_api, exp_cli) = expected
            .get(id)
            .unwrap_or_else(|| panic!("unexpected capability `{id}`"));
        assert_eq!(item["api_surface"].as_str().unwrap(), exp_api);
        assert_eq!(item["cli_command"].as_str().unwrap(), exp_cli);
    }
}

#[test]
fn ingest_ablation_stdin_json_and_ndjson_emit_normalized_records_with_zero_stderr() {
    let out = run_with_stdin_epipe_safe(
        &["ingest-ablation", "--input", "-", "--format", "json"],
        valid_ablation_record_json(),
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty(), "expected 0 B stderr on success");

    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["schema_version"], "fabric.cli.v1");
    assert_eq!(parsed["command"], "ingest-ablation");
    assert_eq!(parsed["data"]["ok"], true);
    assert_eq!(parsed["data"]["record_count"], 1);
    let rec = &parsed["data"]["records"][0];
    assert_eq!(rec["rung_id"], 2);
    assert_eq!(rec["active_patterns"], serde_json::json!(["SDD", "LAR"]));
    assert_eq!(rec["raw_tok_s_micro"], 125_500_000);
    assert_eq!(rec["effective_tok_s_micro"], 100_400_000);
    assert_eq!(rec["mj_per_verified_task_micro"], 42_250_000);
    assert_eq!(rec["verification_yield_bps"], 8_000);
    assert_eq!(rec["record_sha256"].as_str().unwrap().len(), 64);

    // NDJSON mode on batch input
    let ndjson_out = run_with_stdin_epipe_safe(
        &["ingest-ablation", "--input", "-", "--format", "ndjson"],
        four_rung_interference_json(),
    );
    assert_eq!(ndjson_out.status.code(), Some(0));
    assert!(ndjson_out.stderr.is_empty());
    let line = std::str::from_utf8(&ndjson_out.stdout).unwrap().trim();
    assert!(!line.contains('\n'), "NDJSON envelope must be single-line");
    let obj: serde_json::Value = serde_json::from_str(line).expect("valid NDJSON");
    assert_eq!(obj["data"]["record_count"], 7);
}

#[test]
fn analyze_interference_stdin_computes_exact_pairwise_matrix_with_zero_stderr() {
    let out = run_with_stdin_epipe_safe(
        &[
            "analyze-interference",
            "--input",
            "-",
            "--format",
            "json",
            "--coordinate",
            "throughput-tok-s",
            "--additive-band-bps",
            "0",
        ],
        four_rung_interference_json(),
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty(), "expected 0 B stderr on success");

    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["schema_version"], "fabric.cli.v1");
    assert_eq!(parsed["command"], "analyze-interference");
    assert_eq!(parsed["data"]["ok"], true);
    let matrix = &parsed["data"]["matrix"];
    assert_eq!(matrix["coordinate"], "throughput_micro_tok_s");
    assert_eq!(matrix["total_records"], 7);
    assert_eq!(matrix["constructive_pairs"], 1);
    assert_eq!(matrix["destructive_pairs"], 1);
    assert_eq!(matrix["additive_pairs"], 1);
    let pairs = matrix["pairs"].as_array().unwrap();
    assert_eq!(pairs.len(), 3);

    // Order is canonical: (SDD, LSF), (SDD, HWW), (LSF, HWW)
    assert_eq!(pairs[0]["pattern_a"], "SDD");
    assert_eq!(pairs[0]["pattern_b"], "LSF");
    assert_eq!(pairs[0]["overall_classification"], "constructive");

    assert_eq!(pairs[1]["pattern_a"], "SDD");
    assert_eq!(pairs[1]["pattern_b"], "HWW");
    assert_eq!(pairs[1]["overall_classification"], "additive");

    assert_eq!(pairs[2]["pattern_a"], "LSF");
    assert_eq!(pairs[2]["pattern_b"], "HWW");
    assert_eq!(pairs[2]["overall_classification"], "destructive");

    // Object request form with explicit coordinate and additive_band_bps
    let wrapped = format!(
        r#"{{"records": {}, "coordinate": "throughput_micro_tok_s", "additive_band_bps": 0}}"#,
        std::str::from_utf8(four_rung_interference_json()).unwrap()
    );
    let out_wrapped = run_with_stdin_epipe_safe(
        &["analyze-interference", "--input", "-", "--format", "json"],
        wrapped.as_bytes(),
    );
    assert_eq!(out_wrapped.status.code(), Some(0));
    assert!(out_wrapped.stderr.is_empty());
    let parsed_wrapped: serde_json::Value = serde_json::from_slice(&out_wrapped.stdout).unwrap();
    assert_eq!(
        parsed_wrapped["data"]["matrix"]["matrix_sha256"],
        matrix["matrix_sha256"]
    );
}

#[test]
fn strict_flag_parsing_rejects_typos_unknown_and_dangling_flags_with_exit_2() {
    let cases: &[&[&str]] = &[
        &["capabilities", "--json", "--format", "text"],
        &["capabilities", "--table", "--format", "json"],
        &["capabilities", "--json", "--format", "ndjson"],
        &["capabilities", "--format", "bogus"],
        &["capabilities", "--arrow"],
        &["ingest-ablation", "--bogus-flag"],
        &["ingest-ablation", "--inpt", "-"],
        &["ingest-ablation", "--input"],
        &["ingest-ablation", "--input", "-", "--format"],
        &["ingest-ablation", "--input", "-", "--format", "xml"],
        &["ingest-ablation", "--input", "-", "--arrow"],
        &["ingest-ablation", "--input", "", "--format", "json"],
        &["ingest-ablation", "--input", "-", "--input", "-"],
        &["ingest-ablation", "--table", "--format", "json"],
        &["ingest-ablation", "--json", "--format", "text"],
        &["ingest-ablation", "--json", "--format", "ndjson"],
        &["analyze-interference", "--bogus-flag"],
        &["analyze-interference", "--inpt", "-"],
        &["analyze-interference", "--input"],
        &["analyze-interference", "--input", "-", "--format"],
        &["analyze-interference", "--input", "-", "--format", "yaml"],
        &["analyze-interference", "--input", "-", "--arrow"],
        &["analyze-interference", "--input", "-", "--input", "-"],
        &["analyze-interference", "--table", "--format", "json"],
        &["analyze-interference", "--json", "--format", "text"],
        &[
            "analyze-interference",
            "--input",
            "-",
            "--additive-band-bps",
            "not-a-number",
        ],
        &["analyze-interference", "--input", "-", "--coordinate"],
        &[
            "analyze-interference",
            "--input",
            "-",
            "--coordinate",
            "bogus-coord",
        ],
        &[
            "analyze-interference",
            "--input",
            "-",
            "--coordinate",
            "additive-ns",
            "--coordinate",
            "throughput-tok-s",
        ],
        &[
            "analyze-interference",
            "--input",
            "-",
            "--require-live-joules",
            "--require-live-joules",
        ],
    ];
    for args in cases {
        let out = run_with_stdin_epipe_safe(args, valid_ablation_record_json());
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
fn fail_closed_json_rejection_returns_exit_2_including_epipe_safe_oversized_input() {
    let malformed_cases: &[(&str, &[u8])] = &[
        ("empty", b""),
        ("whitespace_only", b"   \n\t  "),
        ("malformed", b"{not valid json"),
        ("truncated", br#"{"rung_id": 0, "active_patterns": []"#),
        (
            "trailing_garbage",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0} trailing"#,
        ),
        (
            "wrong_type_rung_id",
            br#"{"rung_id":"zero","active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
        ),
        (
            "unknown_key",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0,"extra_key":true}"#,
        ),
        (
            "unknown_pattern",
            br#"{"rung_id":0,"active_patterns":["BOGUS"],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
        ),
        (
            "duplicate_json_key",
            br#"{"rung_id":99,"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
        ),
        (
            "null_scalar_field",
            br#"{"rung_id":null,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
        ),
        ("missing_fields", br#"{"rung_id": 0}"#),
    ];

    for (label, payload) in malformed_cases {
        for subcmd in ["ingest-ablation", "analyze-interference"] {
            let out =
                run_with_stdin_epipe_safe(&[subcmd, "--input", "-", "--format", "json"], payload);
            assert_eq!(
                out.status.code(),
                Some(2),
                "{subcmd} case `{label}` expected exit 2, got {:?} stdout={} stderr={}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    // Unknown top-level key and null/wrong-typed override in analyze-interference object wrapper
    for bad_wrapper in [
        br#"{"records": [], "unexpected_flag": 1}"#.as_slice(),
        br#"{"records": [], "additive_band_bps": null}"#.as_slice(),
        br#"{"records": [], "additive_band_bps": "bad"}"#.as_slice(),
    ] {
        let out = run_with_stdin_epipe_safe(
            &[
                "analyze-interference",
                "--input",
                "-",
                "--format",
                "json",
                "--additive-band-bps",
                "50",
            ],
            bad_wrapper,
        );
        assert_eq!(out.status.code(), Some(2));
    }

    // EPIPE-tolerant oversized input (> 1 MiB) must exit 2 without panicking on BrokenPipe
    let oversized = vec![b' '; 1_100_000];
    let out = run_with_stdin_epipe_safe(
        &["ingest-ablation", "--input", "-", "--format", "json"],
        &oversized,
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn invalid_domain_bounds_and_hostile_overflow_return_exit_3_structured_json_zero_stderr() {
    let ingest_domain_cases: &[(&str, &[u8], &str)] = &[
        (
            "rung_id_out_of_bounds",
            br#"{"rung_id":4,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "rung_id_out_of_bounds",
        ),
        (
            "overlap_bps_out_of_bounds",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":10001,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "overlap_bps_out_of_bounds",
        ),
        (
            "effective_exceeds_raw",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":11.0,"mj_per_verified_task":1.0}"#,
            "effective_exceeds_raw",
        ),
        (
            "negative_energy",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":-0.1}"#,
            "negative_metric",
        ),
        (
            "negative_zero_rates",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":-0.0,"effective_tok_s":-0.0,"mj_per_verified_task":-0.0}"#,
            "negative_metric",
        ),
        (
            "rung_0_with_active_pattern",
            br#"{"rung_id":0,"active_patterns":["SDD"],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "rung_pattern_mismatch",
        ),
        (
            "rung_3_with_empty_patterns",
            br#"{"rung_id":3,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "rung_pattern_mismatch",
        ),
        (
            "duplicate_pattern",
            br#"{"rung_id":1,"active_patterns":["SDD","SDD"],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "duplicate_active_pattern",
        ),
        (
            "hostile_u64_max_overflow",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":18446744073709551615,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "arithmetic_overflow",
        ),
        (
            "hostile_u32_max_overlap",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":4294967295,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "overlap_bps_out_of_bounds",
        ),
        (
            "hostile_f64_overflow",
            br#"{"rung_id":0,"active_patterns":[],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":1e308,"effective_tok_s":10.0,"mj_per_verified_task":1.0}"#,
            "arithmetic_overflow",
        ),
    ];

    for (label, payload, expected_code) in ingest_domain_cases {
        let out = run_with_stdin_epipe_safe(
            &["ingest-ablation", "--input", "-", "--format", "json"],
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
        assert_eq!(parsed["command"], "ingest-ablation");
        assert_eq!(parsed["data"]["ok"], false);
        assert_eq!(parsed["data"]["error_code"], *expected_code);
        assert!(!parsed["data"]["error"].as_str().unwrap().is_empty());
    }

    // Analyze-interference domain failures: missing baseline, missing solo, invalid band
    let missing_baseline = br#"[{"rung_id":1,"active_patterns":["SDD"],"llc_load_misses":1,"l1_icache_load_misses":1,"cu_launch_count":1,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}]"#;
    let out = run_with_stdin_epipe_safe(
        &["analyze-interference", "--input", "-", "--format", "json"],
        missing_baseline,
    );
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stderr.is_empty());
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["data"]["ok"], false);
    assert_eq!(parsed["data"]["error_code"], "missing_baseline");

    let out_band = run_with_stdin_epipe_safe(
        &[
            "analyze-interference",
            "--input",
            "-",
            "--format",
            "json",
            "--additive-band-bps",
            "10001",
        ],
        four_rung_interference_json(),
    );
    assert_eq!(out_band.status.code(), Some(3));
    assert!(out_band.stderr.is_empty());
    let parsed_band: serde_json::Value = serde_json::from_slice(&out_band.stdout).unwrap();
    assert_eq!(parsed_band["data"]["ok"], false);
    assert_eq!(
        parsed_band["data"]["error_code"],
        "additive_band_out_of_bounds"
    );

    // Out-of-bounds JSON additive_band_bps must NOT be silently bypassed by CLI --additive-band-bps
    let bad_json_band = format!(
        r#"{{"records": {}, "additive_band_bps": 99999}}"#,
        std::str::from_utf8(four_rung_interference_json()).unwrap()
    );
    let out_bypass = run_with_stdin_epipe_safe(
        &[
            "analyze-interference",
            "--input",
            "-",
            "--format",
            "json",
            "--additive-band-bps",
            "50",
        ],
        bad_json_band.as_bytes(),
    );
    assert_eq!(out_bypass.status.code(), Some(3));
    assert!(out_bypass.stderr.is_empty());
    let parsed_bypass: serde_json::Value = serde_json::from_slice(&out_bypass.stdout).unwrap();
    assert_eq!(parsed_bypass["data"]["ok"], false);
    assert_eq!(
        parsed_bypass["data"]["error_code"],
        "additive_band_out_of_bounds"
    );

    // Inverted rung/pattern invariants in analyze-interference must fail closed with exit 3
    let inverted_suite = br#"[
        {"rung_id":3,"active_patterns":[],"llc_load_misses":10,"l1_icache_load_misses":10,"cu_launch_count":10,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0},
        {"rung_id":0,"active_patterns":["SDD"],"llc_load_misses":10,"l1_icache_load_misses":10,"cu_launch_count":10,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0},
        {"rung_id":0,"active_patterns":["LSF"],"llc_load_misses":10,"l1_icache_load_misses":10,"cu_launch_count":10,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0},
        {"rung_id":0,"active_patterns":["SDD","LSF"],"llc_load_misses":10,"l1_icache_load_misses":10,"cu_launch_count":10,"io_uring_overlap_bps":100,"treewy_zero_copy_rollbacks":0,"raw_tok_s":10.0,"effective_tok_s":10.0,"mj_per_verified_task":1.0}
    ]"#;
    let out_inv = run_with_stdin_epipe_safe(
        &["analyze-interference", "--input", "-", "--format", "json"],
        inverted_suite,
    );
    assert_eq!(out_inv.status.code(), Some(3));
    assert!(out_inv.stderr.is_empty());
    let parsed_inv: serde_json::Value = serde_json::from_slice(&out_inv.stdout).unwrap();
    assert_eq!(parsed_inv["data"]["ok"], false);
    assert_eq!(parsed_inv["data"]["error_code"], "rung_pattern_mismatch");
}

#[test]
fn output_flag_refuses_final_component_symlink_without_touching_target() {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|p| !p.starts_with("/tmp") && !p.starts_with("/dev/shm"))
        .unwrap_or_else(|| PathBuf::from("/data/tmp"));
    let dir = base.join(format!("fabric-w12-symlink-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir under /data/tmp");

    let target = dir.join("sentinel.txt");
    let link = dir.join("out-link.json");
    std::fs::write(&target, b"DO_NOT_OVERWRITE").expect("write sentinel");
    std::os::unix::fs::symlink(&target, &link).expect("create symlink");
    let link_str = link.to_str().unwrap();

    for (subcmd, payload) in [
        ("ingest-ablation", valid_ablation_record_json()),
        ("analyze-interference", four_rung_interference_json()),
    ] {
        let out = run_with_stdin_epipe_safe(
            &[
                subcmd, "--input", "-", "--output", link_str, "--format", "json",
            ],
            payload,
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "{subcmd} must refuse symlink --output with exit 1, stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            std::fs::read(&target).expect("read sentinel"),
            b"DO_NOT_OVERWRITE",
            "{subcmd} must not overwrite symlink target"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
