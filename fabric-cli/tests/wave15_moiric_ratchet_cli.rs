use std::io::{ErrorKind, Write};
use std::os::unix::net::UnixListener;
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
    std::fs::create_dir_all(&dir).expect("create scratch dir under /data/tmp");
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
            let _ = stdin.flush();
        })
    });
    let output = child.wait_with_output().expect("wait fabric");
    if let Some(handle) = writer {
        handle.join().expect("stdin writer thread");
    }
    output
}

fn valid_ratchet_json() -> &'static [u8] {
    br#"{
        "unpinned_power_verified": true,
        "incumbent": {
            "ns_per_tok": 20000000,
            "dual_rail_uj_per_task": 1000000,
            "eval_nll_micro_nats": 2100000,
            "vram_free_serving_mib": 620,
            "vram_idle_parked_mib": 0,
            "ui_frame_p99_us": 12000,
            "sse_p95_over_p50_bps": 13000
        },
        "candidate": {
            "ns_per_tok": 19500000,
            "dual_rail_uj_per_task": 980000,
            "eval_nll_micro_nats": 2100200,
            "vram_free_serving_mib": 580,
            "vram_idle_parked_mib": 0,
            "ui_frame_p99_us": 11500,
            "sse_p95_over_p50_bps": 12800
        },
        "postures": [
            {
                "posture": "auto_escalate",
                "verified_pass_bps": 9100,
                "mean_dual_rail_uj": 950000,
                "mean_cloud_nusd": 420000,
                "mean_wall_us": 1850000,
                "false_escalation_bps": 1800
            },
            {
                "posture": "confirm_escalate",
                "verified_pass_bps": 9050,
                "mean_dual_rail_uj": 820000,
                "mean_cloud_nusd": 190000,
                "mean_wall_us": 2400000,
                "false_escalation_bps": 750
            },
            {
                "posture": "two_band_hysteresis",
                "verified_pass_bps": 9250,
                "mean_dual_rail_uj": 790000,
                "mean_cloud_nusd": 140000,
                "mean_wall_us": 1620000,
                "false_escalation_bps": 420
            }
        ]
    }"#
}

#[test]
fn evaluate_ratchet_emits_canonical_json_ndjson_and_text_with_zero_stderr() {
    let out = run_with_stdin_epipe_safe(
        &["evaluate-ratchet", "--input", "-", "--format", "json"],
        valid_ratchet_json(),
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty(), "expected 0 B stderr on piped JSON");

    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["schema_version"], "fabric.cli.v1");
    assert_eq!(parsed["command"], "evaluate-ratchet");
    assert_eq!(parsed["data"]["ok"], true);
    let report = &parsed["data"]["report"];
    assert_eq!(report["verdict"], "promote");
    assert_eq!(report["deadband_bps"], 50);
    assert_eq!(report["unpinned_power_verified"], true);
    assert_eq!(report["ns_per_tok"]["tier"], "improved");
    assert_eq!(report["ns_per_tok"]["improvement_bps"], 250);
    assert_eq!(
        report["escalation_pareto"]["winning_posture"],
        "two_band_hysteresis"
    );
    assert_eq!(report["report_sha256"].as_str().unwrap().len(), 64);

    // NDJSON single-line mode.
    let nd = run_with_stdin_epipe_safe(
        &["evaluate-ratchet", "--input", "-", "--format", "ndjson"],
        valid_ratchet_json(),
    );
    assert_eq!(nd.status.code(), Some(0));
    assert!(nd.stderr.is_empty());
    assert_eq!(std::str::from_utf8(&nd.stdout).unwrap().lines().count(), 1);

    // Text mode.
    let txt = run_with_stdin_epipe_safe(
        &["evaluate-ratchet", "--input", "-", "--format", "text"],
        valid_ratchet_json(),
    );
    assert_eq!(txt.status.code(), Some(0));
    assert!(txt.stderr.is_empty());
    let txt_str = std::str::from_utf8(&txt.stdout).unwrap();
    assert!(txt_str.contains("verdict=promote"));
    assert!(txt_str.contains("winning_posture=two_band_hysteresis"));
}

#[test]
fn unpinned_power_domain_rejection_exits_3_with_zero_stderr() {
    let unpinned = String::from_utf8(valid_ratchet_json().to_vec())
        .unwrap()
        .replace(
            "\"unpinned_power_verified\": true",
            "\"unpinned_power_verified\": false",
        );
    let out = run_with_stdin_epipe_safe(
        &["evaluate-ratchet", "--input", "-", "--format", "json"],
        unpinned.as_bytes(),
    );
    assert_eq!(out.status.code(), Some(3));
    assert!(
        out.stderr.is_empty(),
        "expected 0 B stderr on domain reject"
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["data"]["ok"], false);
    assert_eq!(parsed["data"]["error_code"], "unpinned_power_unverified");
}

#[test]
fn rejects_hostile_json_flag_smuggling_and_oversized_payload_with_exit_2() {
    let hostile: &[&[u8]] = &[
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":-0}}"#,
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":-1e-60}}"#,
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":12.5}}"#,
        br#"{"unpinned_power_verified":true,"incumbent":{"ns_per_tok":null}}"#,
    ];
    for case in hostile {
        let out = run_with_stdin_epipe_safe(
            &["evaluate-ratchet", "--input", "-", "--format", "json"],
            case,
        );
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stderr.is_empty(), "expected 0 B stderr in JSON mode");
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
        assert_eq!(parsed["data"]["ok"], false);
    }

    // Strict CLI flag checks (dangling --, flag smuggling --input=--*, conflicts, duplicates).
    for args in &[
        &["evaluate-ratchet", "--"][..],
        &["evaluate-ratchet", "--input", "-", "--"][..],
        &["evaluate-ratchet", "--input=--smuggled", "--format", "json"][..],
        &[
            "evaluate-ratchet",
            "--input",
            "-",
            "--output=--smuggled-out",
            "--format",
            "json",
        ][..],
        &["evaluate-ratchet", "--json", "--format", "text"][..],
        &["evaluate-ratchet", "--arrow", "--input", "-"][..],
        &["evaluate-ratchet", "--input", "-", "--input", "-"][..],
    ] {
        let out = run_with_stdin_epipe_safe(args, valid_ratchet_json());
        assert_eq!(out.status.code(), Some(2), "args={args:?}");
        assert!(out.stdout.is_empty(), "args={args:?}");
    }

    // Bounded 16 MiB + 1 byte stdin rejected cleanly with exit 2 and 0 B stderr in JSON mode.
    let oversized = vec![b' '; 16 * 1024 * 1024 + 64];
    let out = run_with_stdin_epipe_safe(
        &["evaluate-ratchet", "--input", "-", "--format", "json"],
        &oversized,
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stderr.is_empty(),
        "expected 0 B stderr on oversized JSON"
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["data"]["ok"], false);
    assert_eq!(parsed["data"]["error_code"], "input_too_large");
}

#[test]
fn pre_open_rejects_unix_fifo_socket_symlink_and_directory_with_exit_1() {
    let dir = non_tmp_scratch_dir("fabric-w15-preopen");
    let fifo = dir.join("input.fifo");
    let sock = dir.join("input.sock");
    let real = dir.join("real.json");
    let link = dir.join("link.json");
    let subdir = dir.join("subdir");

    std::fs::write(&real, valid_ratchet_json()).expect("write real json");
    std::os::unix::fs::symlink(&real, &link).expect("create symlink");
    std::fs::create_dir(&subdir).expect("create subdir");
    let _listener = UnixListener::bind(&sock).expect("bind unix socket");
    let mkfifo_status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(mkfifo_status.success(), "mkfifo failed");

    for bad_path in [&fifo, &sock, &link, &subdir] {
        let out = Command::new(fabric_bin())
            .args([
                "evaluate-ratchet",
                "--input",
                bad_path.to_str().unwrap(),
                "--format",
                "json",
            ])
            .output()
            .expect("run fabric on bad input");
        assert_eq!(
            out.status.code(),
            Some(1),
            "expected exit 1 for {}, got {:?}",
            bad_path.display(),
            out.status.code()
        );
        assert!(out.stdout.is_empty());
    }

    // Pre-open refusal on --output for FIFO, socket, symlink, directory.
    for bad_out in [&fifo, &sock, &link, &subdir] {
        let out = run_with_stdin_epipe_safe(
            &[
                "evaluate-ratchet",
                "--input",
                "-",
                "--output",
                bad_out.to_str().unwrap(),
                "--format",
                "json",
            ],
            valid_ratchet_json(),
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "expected exit 1 for output {}",
            bad_out.display()
        );
        assert!(out.stdout.is_empty());
    }

    let _ = std::fs::remove_dir_all(&dir);
}
