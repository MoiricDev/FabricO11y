use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn fabric_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric")
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn build_sgntsat_frame() -> Vec<u8> {
    let mut body = [0u8; 128];
    body[0..8].copy_from_slice(b"SGNTSAT\0");
    body[8..12].copy_from_slice(&1u32.to_le_bytes()); // version
    body[12..16].copy_from_slice(&0u32.to_le_bytes()); // flags
    body[16..48].copy_from_slice(&[0xAB; 32]); // workload_sha256
    body[48..52].copy_from_slice(&7u32.to_le_bytes()); // gpu_profile_id
    body[52..56].copy_from_slice(&180u32.to_le_bytes()); // window_secs
    body[56..64].copy_from_slice(&450_000u64.to_le_bytes()); // achieved_gflops (450 TFLOPS)
    body[64..72].copy_from_slice(&989_000u64.to_le_bytes()); // peak_gflops
    body[72..80].copy_from_slice(&1_500_000u64.to_le_bytes()); // achieved_hbm_mb_s (1500 GB/s)
    body[80..88].copy_from_slice(&3_350_000u64.to_le_bytes()); // peak_hbm_mb_s
    body[88..96].copy_from_slice(&52_000_000_000u64.to_le_bytes()); // active_vram_bytes
    body[96..104].copy_from_slice(&80_000_000_000u64.to_le_bytes()); // total_vram_bytes
    body[104..112].copy_from_slice(&42_500_000u64.to_le_bytes()); // energy_uj (42.5 J)
    body[112..120].copy_from_slice(&250_000u64.to_le_bytes()); // tokens_processed
    body[120] = 0; // Saturated
    let digest = Sha256::digest(body);
    let mut frame = Vec::with_capacity(160);
    frame.extend_from_slice(&body);
    frame.extend_from_slice(&digest);
    frame
}

fn build_sgntcoun_frame() -> Vec<u8> {
    let mut body = Vec::with_capacity(104 + 2 * 72);
    body.extend_from_slice(b"SGNTCOUN");
    body.extend_from_slice(&1u32.to_le_bytes()); // version
    body.extend_from_slice(&0u32.to_le_bytes()); // flags
    body.extend_from_slice(&[0x11; 32]); // prompt_corpus_sha256
    body.extend_from_slice(&[0x22; 32]); // candidate_artifact_sha256
    body.extend_from_slice(&2u16.to_le_bytes()); // min_quorum
    body.extend_from_slice(&7500u16.to_le_bytes()); // approval_threshold_bps (75%)
    body.push(0); // Approved
    body.extend_from_slice(&[0u8; 3]); // reserved
    body.extend_from_slice(&1_760_000_000_000_000_000u64.to_le_bytes()); // timestamp_ns
    body.extend_from_slice(&2u32.to_le_bytes()); // vote_count
    body.extend_from_slice(&[0u8; 4]); // reserved
    assert_eq!(body.len(), 104);

    for (teacher_byte, score) in [(0x31u8, 9200u16), (0x32u8, 8800u16)] {
        body.extend_from_slice(&[teacher_byte; 32]); // teacher_id_sha256 (strictly ascending)
        body.extend_from_slice(&[0x44; 32]); // model_revision_sha256
        body.extend_from_slice(&score.to_le_bytes()); // score_bps
        body.push(0); // Approved
        body.extend_from_slice(&[0u8; 5]); // reserved
    }
    assert_eq!(body.len(), 248);

    let digest = Sha256::digest(&body);
    let mut frame = Vec::with_capacity(280);
    frame.extend_from_slice(&body);
    frame.extend_from_slice(&digest);
    frame
}

fn run_with_stdin(args: &[&str], stdin_bytes: &[u8]) -> std::process::Output {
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
        .expect("stdin")
        .write_all(stdin_bytes)
        .expect("write stdin");
    child.wait_with_output().expect("wait fabric")
}

#[test]
fn fabric_capabilities_json_matches_capabilities_toml_one_to_one() {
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

    let out = Command::new(fabric_bin())
        .args(["capabilities", "--json"])
        .output()
        .expect("run fabric capabilities --json");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["schema_version"], "fabric.cli.v1");
    assert_eq!(parsed["command"], "capabilities");
    let reported = parsed["data"]["capabilities"]
        .as_array()
        .expect("capabilities array");
    assert_eq!(reported.len(), expected.len());
    for item in reported {
        let id = item["id"].as_str().unwrap();
        let (exp_api, exp_cli) = expected
            .get(id)
            .unwrap_or_else(|| panic!("unexpected capability id `{id}`"));
        assert_eq!(item["api_surface"].as_str().unwrap(), exp_api);
        assert_eq!(item["cli_command"].as_str().unwrap(), exp_cli);
        assert!(!item["input_formats"].as_array().unwrap().is_empty());
        assert!(!item["output_formats"].as_array().unwrap().is_empty());
    }

    // NDJSON mode emits one JSON object per capability line.
    let ndjson_out = Command::new(fabric_bin())
        .args(["capabilities", "--format", "ndjson"])
        .output()
        .expect("run fabric capabilities --format ndjson");
    assert!(ndjson_out.status.success());
    let lines: Vec<&str> = std::str::from_utf8(&ndjson_out.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), expected.len());
    for line in lines {
        let obj: serde_json::Value = serde_json::from_str(line).expect("valid NDJSON line");
        assert!(expected.contains_key(obj["id"].as_str().unwrap()));
    }
}

#[test]
fn ingest_receipt_accepts_binary_sgntsat_sgntcoun_and_signet_json_on_stdin() {
    // 1. Binary SGNTSAT\0 160-byte frame
    let sat_frame = build_sgntsat_frame();
    let out = run_with_stdin(&["ingest-receipt", "--input", "-", "--json"], &sat_frame);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["command"], "ingest-receipt");
    assert_eq!(parsed["data"]["verified"], true);
    assert_eq!(parsed["data"]["format"], "binary_sgntsat");
    assert_eq!(parsed["data"]["kind"], "foundry_saturation");
    assert_eq!(parsed["data"]["verdict"], "saturated");
    assert_eq!(parsed["data"]["healthy"], true);
    assert_eq!(parsed["data"]["energy_microjoules"], 42_500_000);
    assert_eq!(parsed["data"]["tokens_processed"], 250_000);

    // 2. Binary SGNTCOUN signed frame
    let coun_frame = build_sgntcoun_frame();
    let out = run_with_stdin(&["ingest-receipt", "--input", "-", "--json"], &coun_frame);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["data"]["verified"], true);
    assert_eq!(parsed["data"]["format"], "binary_sgntcoun");
    assert_eq!(parsed["data"]["kind"], "teacher_council");
    assert_eq!(parsed["data"]["verdict"], "approved");
    assert_eq!(parsed["data"]["vote_count"], 2);
    assert_eq!(parsed["data"]["approved_votes"], 2);

    // 3. Signet JSON council receipt
    let json_council = br#"{
        "kind": "teacher_council",
        "version": 1,
        "prompt_corpus_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
        "candidate_artifact_sha256": "2222222222222222222222222222222222222222222222222222222222222222",
        "min_quorum": 2,
        "approval_threshold_bps": 7500,
        "timestamp_ns": 1760000000000000000,
        "final_verdict": "approved",
        "votes": [
            {
                "teacher_id_sha256": "3131313131313131313131313131313131313131313131313131313131313131",
                "model_revision_sha256": "4444444444444444444444444444444444444444444444444444444444444444",
                "score_bps": 9100,
                "verdict": "approved"
            },
            {
                "teacher_id_sha256": "3232323232323232323232323232323232323232323232323232323232323232",
                "model_revision_sha256": "4444444444444444444444444444444444444444444444444444444444444444",
                "score_bps": 8900,
                "verdict": "approved"
            }
        ]
    }"#;
    let out = run_with_stdin(&["ingest-receipt", "--input", "-", "--json"], json_council);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["data"]["verified"], true);
    assert_eq!(parsed["data"]["kind"], "teacher_council");
    assert_eq!(parsed["data"]["verdict"], "approved");

    // 4. Piped `signet receipt verify --format json` summary payload
    let signet_cli_json = br#"{"ok":true,"verified":true,"kind":"FoundrySaturation","verdict":"saturated","gpu_profile_id":7,"compute_util_bps":4550,"hbm_util_bps":4477,"energy_microjoules":42500000,"tokens_processed":250000,"receipt_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
    let out = run_with_stdin(
        &["ingest-receipt", "--input", "-", "--json"],
        signet_cli_json,
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["data"]["verified"], true);
    assert_eq!(parsed["data"]["format"], "json_signet_cli_saturation");
    assert_eq!(parsed["data"]["kind"], "foundry_saturation");
    assert_eq!(parsed["data"]["verdict"], "saturated");
}

#[test]
fn ingest_receipt_rejects_tampered_binary_frame_with_exit_3() {
    let mut tampered = build_sgntsat_frame();
    tampered[60] ^= 0x01; // flip 1 bit in achieved_gflops
    let out = run_with_stdin(&["ingest-receipt", "--input", "-", "--json"], &tampered);
    assert_eq!(
        out.status.code(),
        Some(3),
        "expected exit code 3 on tampered digest, stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("structured JSON rejection");
    assert_eq!(parsed["data"]["verified"], false);
    assert!(
        parsed["data"]["error"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("digest")
    );
}
