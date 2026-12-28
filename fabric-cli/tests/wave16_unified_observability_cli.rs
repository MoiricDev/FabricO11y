#![forbid(unsafe_code)]
//! Wave 16 Room-1 frozen black-box CLI & fault-injection verifier (`W16-4`).

use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn fabric_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric")
}

fn watchdog_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric-watchdog")
}

fn non_tmp_dir(tag: &str) -> PathBuf {
    let base = std::env::var("TMPDIR").unwrap_or_else(|_| "/data/tmp".to_string());
    let dir = PathBuf::from(base).join(format!(
        "fabric-w16-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("create non-tmp scratch dir");
    dir
}

fn run_fabric_stdin(args: &[&str], stdin_bytes: &[u8]) -> std::process::Output {
    let mut child = Command::new(fabric_bin())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn fabric");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(stdin_bytes)
        .expect("write stdin");
    child.wait_with_output().expect("wait fabric")
}

#[test]
fn capabilities_cli_reports_unified_observability_tui_and_no_edge_hud() {
    let out = Command::new(fabric_bin())
        .args(["capabilities", "--json"])
        .output()
        .expect("run capabilities");
    assert!(out.status.success());
    assert!(out.stderr.is_empty(), "0 B stderr on piped JSON");
    let v: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    let caps = v["data"]["capabilities"].as_array().expect("caps array");
    assert_eq!(caps.len(), 15);
    assert!(caps.iter().all(|c| c["id"] != "edge-hud-session-projector"));
    assert!(caps.iter().any(|c| c["id"] == "unified-observability-tui"));
}

#[test]
fn tui_exports_ansi_json_and_png_at_the_size_it_was_given() {
    let dir = non_tmp_dir("render");
    let run = |args: &[&str]| {
        let out = Command::new(fabric_bin())
            .args(["tui", "--demo"])
            .args(args)
            .output()
            .expect("run fabric tui");
        assert!(out.status.success(), "{args:?}");
        assert!(out.stderr.is_empty(), "{args:?}");
        out.stdout
    };

    let ansi = String::from_utf8(run(&["--cols", "160", "--rows", "45"])).expect("utf8 ansi");
    assert_eq!(ansi.lines().count(), 45, "the overview never scrolls");
    for title in ["Silicon", "Memory", "Inference", "Custody", "Collector"] {
        assert!(ansi.contains(title), "missing {title}");
    }

    let titles = ["Silicon", "Memory", "Inference", "Custody", "Collector"];
    for (index, title) in titles.iter().enumerate() {
        let detail = run(&["--section", &(index + 1).to_string()]);
        let detail = String::from_utf8(detail).expect("utf8 detail");
        assert!(detail.contains(title) && detail.contains("esc back"));
    }

    let json: Value = serde_json::from_slice(&run(&["--format", "json"])).expect("json");
    assert_eq!(json["data"]["demo"], true);
    assert_eq!(
        json["data"]["view"]["sections"].as_array().unwrap().len(),
        5
    );

    let png_path = dir.join("deck.png");
    run(&["--format", "png", "--output", png_path.to_str().unwrap()]);
    let png_bytes = fs::read(&png_path).expect("read png");
    assert!(png_bytes.len() > 1024);
    assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n", "valid PNG signature");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tui_hostile_cli_gates_fifo_ulimit_strict_json_and_flags() {
    let dir = non_tmp_dir("hostile");

    // 1. Pre-open FIFO rejection -> exit 1
    let fifo = dir.join("trap.fifo");
    let mkfifo_status = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
    assert!(mkfifo_status.success());
    let out_fifo = Command::new(fabric_bin())
        .args(["tui", "--validate-dashboard", fifo.to_str().unwrap()])
        .output()
        .expect("run fifo test");
    assert_eq!(out_fifo.status.code(), Some(1), "FIFO must exit 1");

    // 2. Hostile JSON (mean aggregation) -> exit 2 or 3, 0 B stderr
    let bad_json = br#"{"id":"t0-bad","tier":0,"refresh_interval_s":15,"annotations_enabled":true,"panels":[{"id":"p1","title":"Lat","perspective":"reliability","signal":"service.latency_p99_us","signal_kind":"latency_histogram","aggregation":"mean","exemplar_field":"trace_id"}]}"#;
    let out_bad = run_fabric_stdin(&["tui", "--validate-dashboard", "-"], bad_json);
    assert!(matches!(out_bad.status.code(), Some(2) | Some(3)));
    assert!(
        out_bad.stderr.is_empty(),
        "0 B stderr on strict JSON failure"
    );

    // 3. ulimit -v 524288 bounded read on malformed/huge input -> exit 2/3, 0 B stderr
    let cmd = format!(
        "ulimit -v 524288 && printf '%s' '{{\"id\":\"t0-x\",\"tier\":0,\"refresh_interval_s\":1,\"annotations_enabled\":true,\"panels\":[]}}' | {} tui --validate-dashboard -",
        fabric_bin()
    );
    let out_ulimit = Command::new("bash")
        .args(["-c", &cmd])
        .output()
        .expect("run ulimit test");
    assert!(
        matches!(out_ulimit.status.code(), Some(2) | Some(3)),
        "expected exit 2/3 under ulimit -v 524288, got {:?}",
        out_ulimit.status.code()
    );
    assert!(out_ulimit.stderr.is_empty(), "0 B stderr under ulimit");

    // 4. Flag smuggling / unknown flag -> exit 2
    let out_flag = Command::new(fabric_bin())
        .args(["tui", "--bogus-flag"])
        .output()
        .expect("run bogus flag");
    assert_eq!(out_flag.status.code(), Some(2));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn out_of_band_watchdog_binary_and_fault_matrix_t01_through_t06() {
    let dir = non_tmp_dir("faults");

    // Watchdog healthy at 60s
    let out_ok = Command::new(watchdog_bin())
        .args(["--last-heartbeat-s", "1000", "--now-s", "1060", "--json"])
        .output()
        .expect("run watchdog healthy");
    assert_eq!(out_ok.status.code(), Some(0));
    assert!(out_ok.stderr.is_empty());
    let v_ok: Value = serde_json::from_slice(&out_ok.stdout).expect("watchdog ok json");
    assert_eq!(v_ok["should_page"], false);

    // Watchdog out-of-band page at 180s silence
    let out_page = Command::new(watchdog_bin())
        .args(["--last-heartbeat-s", "1000", "--now-s", "1180", "--json"])
        .output()
        .expect("run watchdog page");
    assert_eq!(out_page.status.code(), Some(2));
    assert!(out_page.stderr.is_empty());
    let v_page: Value = serde_json::from_slice(&out_page.stdout).expect("watchdog page json");
    assert_eq!(v_page["should_page"], true);
    assert_eq!(v_page["state"], "out_of_band_page");

    // All 6 Fault-Injection Acceptance Tests (T-01..T-06)
    let matrix_path = dir.join("w16_fabrico11y_fault_matrix.json");
    let out_matrix = Command::new(fabric_bin())
        .args(["tui", "--run-fault-matrix", matrix_path.to_str().unwrap()])
        .output()
        .expect("run fault matrix");
    assert!(
        out_matrix.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_matrix.stderr)
    );
    let raw = fs::read_to_string(Path::new(&matrix_path)).expect("read matrix");
    let m: Value = serde_json::from_str(&raw).expect("parse matrix");
    assert_eq!(m["all_passed"], true);
    let tests = m["tests"].as_array().expect("tests array");
    assert_eq!(tests.len(), 6);
    for (idx, id) in ["T-01", "T-02", "T-03", "T-04", "T-05", "T-06"]
        .iter()
        .enumerate()
    {
        assert_eq!(tests[idx]["id"], *id);
        assert_eq!(tests[idx]["passed"], true, "fault test {id} must pass");
    }

    let _ = fs::remove_dir_all(&dir);
}
