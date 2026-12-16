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
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).unwrap();
    ScratchDir(dir)
}

fn seed_sovereign_store(data_dir: &Path) {
    let catalog = CatalogStore::open(data_dir).unwrap();
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let now = fabric_store::now_unix_ms();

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

#[test]
fn wave9_doctor_and_drift_surface_hardware_faults_and_toploc_failures() {
    use fabric_core::conventions::{
        ENERGY_JOULES_PER_TOKEN, HARDWARE_ACCOMMODATION, HARDWARE_COMPONENT,
        HARDWARE_QUARANTINED_PAGES, HARDWARE_SMID_OR_CORE, HARDWARE_SYMPTOM,
        MESH_FALLBACK_T2_COUNT, MESH_RTT_US, MESH_TOPLOC_VERDICT, SILICON_PHASE,
    };

    let scratch = non_tmp_scratch("wave9-health");
    let data_dir = scratch.0.join("data");
    let tmp_dir = scratch.0.join("tmp");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let catalog = CatalogStore::open(&data_dir).unwrap();
    let olap = OlapParquetStore::new(catalog.layout().clone());
    let now = fabric_store::now_unix_ms();

    olap.write_logs(&[LogRecord {
        timestamp_ms: now - 1_000,
        level: "warn".into(),
        source: "acumen-health".into(),
        unit: "acumen.service".into(),
        message: "non-ECC page retired and TOPLOC mismatch".into(),
        attributes_json: serde_json::json!({
            "correlation_id": "corr-w9-cli",
            SILICON_PHASE: "hybrid_moe",
            ENERGY_JOULES_PER_TOKEN: 0.55,
            MESH_RTT_US: 890.0,
            MESH_TOPLOC_VERDICT: "corrupt",
            MESH_FALLBACK_T2_COUNT: 3,
            HARDWARE_COMPONENT: "vram_page",
            HARDWARE_SYMPTOM: "vram_crc_error",
            HARDWARE_SMID_OR_CORE: "sm:7",
            HARDWARE_ACCOMMODATION: "page_retire_reload",
            HARDWARE_QUARANTINED_PAGES: 4,
        })
        .to_string(),
    }])
    .unwrap();

    // 1. fabric doctor --json flags silicon_hardware_health failure.
    let doc_out = run_fabric(&data_dir, &tmp_dir, &["doctor", "--json"]);
    let doc_json: serde_json::Value = serde_json::from_slice(&doc_out.stdout).unwrap();
    assert_eq!(doc_json["data"]["healthy"], false);
    let checks = doc_json["data"]["checks"].as_array().unwrap();
    let hw_check = checks
        .iter()
        .find(|c| c["name"] == "silicon_hardware_health")
        .expect("silicon_hardware_health check must be present");
    assert_eq!(hw_check["passed"], false);
    let actual = hw_check["actual"].as_str().unwrap();
    assert!(actual.contains("vram_page:vram_crc_error@sm:7"), "{actual}");
    assert!(actual.contains("quarantined_pages=4"), "{actual}");
    assert!(actual.contains("toploc_failures=1"), "{actual}");

    // 2. fabric drift --sovereign --json surfaces hardware + TOPLOC findings.
    let drift_out = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "drift",
            "--sovereign",
            "--correlation-id",
            "corr-w9-cli",
            "--json",
        ],
    );
    let drift_json: serde_json::Value = serde_json::from_slice(&drift_out.stdout).unwrap();
    assert_eq!(
        drift_json["data"]["silicon_health"]["max_quarantined_pages"],
        4
    );
    assert_eq!(
        drift_json["data"]["silicon_health"]["mesh_toploc_failures"],
        1
    );
    let findings = drift_json["data"]["findings"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f["target"] == "hardware:vram_page:vram_crc_error@sm:7")
    );
    assert!(
        findings
            .iter()
            .any(|f| f["target"] == "hardware:quarantined_pages" && f["severity"] == "critical")
    );
    assert!(
        findings
            .iter()
            .any(|f| f["target"] == "mesh:toploc_verdict" && f["severity"] == "critical")
    );

    // 3. fabric drift --sovereign --table renders SILICON & HARDWARE HEALTH.
    let table_out = run_fabric(
        &data_dir,
        &tmp_dir,
        &[
            "drift",
            "--sovereign",
            "--correlation-id",
            "corr-w9-cli",
            "--table",
        ],
    );
    let table_str = String::from_utf8_lossy(&table_out.stdout);
    assert!(
        table_str.contains("SILICON & HARDWARE HEALTH"),
        "{table_str}"
    );
}
