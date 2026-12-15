use chrono::Utc;
use fabric_core::conventions::{
    ACCELERATOR_CLOCK_MHZ, ACUMEN_D8_HASH, ACUMEN_LORA_SHA256, ACUMEN_ROUTER_DISPERSION_PPM,
    ACUMEN_T0_HITS, ACUMEN_T1_HITS, ACUMEN_T2_HITS, ACUMEN_TOP32_ENTROPY_UNATS,
    ACUMEN_VSA_CYCLE_Q16, HEXCORE_VOC_ACTION, HEXCORE_WARRANT_STATUS, IMPRINT_CANARY_VERDICT,
    IMPRINT_DELTA_NLL_UB_UNATS,
};
use fabric_core::{LogRecord, MetricPoint, TraceSpanRecord};
use fabric_store::{CatalogStore, OlapParquetStore};
use std::path::{Path, PathBuf};
use std::process::Command;

struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn non_tmp_scratch(name: &str) -> ScratchDir {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    assert!(
        !root.starts_with("/tmp") && !root.starts_with("/dev/shm"),
        "CARGO_TARGET_TMPDIR must not live under /tmp or /dev/shm: {}",
        root.display()
    );
    std::fs::create_dir_all(root).unwrap();
    let dir = root.join(format!(
        "fabric-cli-{name}-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    ScratchDir(dir)
}

fn seed_sovereign_store(data_dir: &Path) {
    let catalog = CatalogStore::open(data_dir).unwrap();
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let now = Utc::now().timestamp_millis();

    let mut logs = Vec::new();
    let mut traces = Vec::new();
    let mut metrics = Vec::new();

    for idx in 0..16i64 {
        let ts = now - (16 - idx) * 1_000;
        let t2_hits = if idx < 8 { 0 } else { 2 + (idx % 3) };
        let warrant = if idx == 0 { "denied" } else { "granted" };
        let clock_mhz = if idx < 8 { 1800 } else { 900 };
        let latency_ms = if idx < 8 { 10.0 } else { 55.0 + (idx as f64) };

        logs.push(LogRecord {
            timestamp_ms: ts,
            level: "info".into(),
            source: "acumen".into(),
            unit: "acumen.service".into(),
            message: format!("sovereign-cli-{idx}"),
            attributes_json: serde_json::json!({
                "correlation_id": "corr-sov-1",
                ACUMEN_T0_HITS: 30,
                ACUMEN_T1_HITS: 3,
                ACUMEN_T2_HITS: t2_hits,
                ACUMEN_TOP32_ENTROPY_UNATS: 1_500_000,
                ACUMEN_ROUTER_DISPERSION_PPM: 800_000,
                ACUMEN_VSA_CYCLE_Q16: 65_536,
                ACUMEN_LORA_SHA256: "cli-lora-sha256",
                ACUMEN_D8_HASH: "cli-d8-hash",
                HEXCORE_WARRANT_STATUS: warrant,
                HEXCORE_VOC_ACTION: "admit",
                IMPRINT_DELTA_NLL_UB_UNATS: 25_000,
                IMPRINT_CANARY_VERDICT: "pass",
                ACCELERATOR_CLOCK_MHZ: clock_mhz,
            })
            .to_string(),
        });

        traces.push(TraceSpanRecord {
            timestamp_ms: ts,
            trace_id: "trace-cli-1".into(),
            span_id: format!("span-cli-{idx}"),
            parent_span_id: None,
            name: "sovereign.turn".into(),
            service: "acumen".into(),
            duration_ms: latency_ms,
            status: "ok".into(),
            attributes_json: serde_json::json!({
                "correlation_id": "corr-sov-1",
                "nomos.gate": "G-01",
                ACUMEN_LORA_SHA256: "cli-lora-sha256",
                HEXCORE_WARRANT_STATUS: warrant,
            })
            .to_string(),
        });

        metrics.push(MetricPoint {
            timestamp_ms: ts,
            name: "acumen.turn.latency_ms".into(),
            value: latency_ms,
            host: "fedora-blade".into(),
            slice: "sovereign.slice".into(),
            unit: "acumen.service".into(),
            pid: Some(777),
            labels_json: serde_json::json!({
                "correlation_id": "corr-sov-1",
                ACUMEN_T2_HITS: t2_hits,
                ACCELERATOR_CLOCK_MHZ: clock_mhz,
            })
            .to_string(),
        });
    }

    olap.write_logs(&logs).unwrap();
    olap.write_traces(&traces).unwrap();
    olap.write_metrics(&metrics).unwrap();
}

fn run_fabric(data_dir: &Path, tmp_dir: &Path, extra_args: &[&str]) -> std::process::Output {
    let out = Command::new(env!("CARGO_BIN_EXE_fabric"))
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--tmp-dir")
        .arg(tmp_dir)
        .args(extra_args)
        .output()
        .expect("spawn fabric binary");
    assert!(
        out.status.success(),
        "fabric {:?} failed: {}",
        extra_args,
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

#[test]
fn sovereign_cli_query_logs_sovereign_and_drift_json_and_table() {
    let scratch = non_tmp_scratch("sovereign-cli");
    let data_dir = scratch.0.join("data");
    let tmp_dir = scratch.0.join("tmp");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&tmp_dir).unwrap();
    seed_sovereign_store(&data_dir);

    // 1. fabric query logs --warrant-status granted --where acumen.t2_hits>=2 --json
    let logs_out = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "query",
            "logs",
            "--warrant-status",
            "granted",
            "--where",
            "acumen.t2_hits>=2",
            "--json",
        ],
    );
    let logs_json: serde_json::Value = serde_json::from_slice(&logs_out.stdout).unwrap();
    assert_eq!(logs_json["data"]["row_count"], 8);

    // 2. fabric query sovereign --correlation-id corr-sov-1 --json and --table
    let sov_json_a = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "query",
            "sovereign",
            "--correlation-id",
            "corr-sov-1",
            "--json",
        ],
    );
    let sov_json_b = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "query",
            "sovereign",
            "--correlation-id",
            "corr-sov-1",
            "--json",
        ],
    );
    let sov_a: serde_json::Value = serde_json::from_slice(&sov_json_a.stdout).unwrap();
    let sov_b: serde_json::Value = serde_json::from_slice(&sov_json_b.stdout).unwrap();
    assert_eq!(sov_a["data"], sov_b["data"]);
    assert!(sov_a["data"].to_string().contains("corr-sov-1"));
    assert!(sov_a["data"].to_string().contains("cli-lora-sha256"));

    let sov_table = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "query",
            "sovereign",
            "--correlation-id",
            "corr-sov-1",
            "--table",
        ],
    );
    let sov_table_str = String::from_utf8_lossy(&sov_table.stdout);
    assert!(sov_table_str.contains("corr-sov-1"));

    // 3. fabric drift --sovereign --correlation-id corr-sov-1 --json and --table
    let drift_json_out = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "drift",
            "--sovereign",
            "--correlation-id",
            "corr-sov-1",
            "--json",
        ],
    );
    let drift_json: serde_json::Value = serde_json::from_slice(&drift_json_out.stdout).unwrap();
    assert!(drift_json["data"].get("regime_shifts").is_some());
    assert!(drift_json["data"].get("attributions").is_some());
    assert!(drift_json["data"].get("sovereign_lineage").is_some());

    let drift_table_out = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "drift",
            "--sovereign",
            "--correlation-id",
            "corr-sov-1",
            "--table",
        ],
    );
    let drift_table_str = String::from_utf8_lossy(&drift_table_out.stdout);
    assert!(!drift_table_str.trim().is_empty());
    assert!(drift_table_str.contains("corr-sov-1"));
}
