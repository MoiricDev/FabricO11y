use fabric_core::conventions::{
    ACCELERATOR_CLOCK_MHZ, ACUMEN_D8_HASH, ACUMEN_LORA_SHA256, ACUMEN_ROUTER_DISPERSION_PPM,
    ACUMEN_T0_HITS, ACUMEN_T1_HITS, ACUMEN_T2_HITS, ACUMEN_TOP32_ENTROPY_UNATS,
    ACUMEN_VSA_CYCLE_Q16, HEXCORE_VOC_ACTION, HEXCORE_WARRANT_STATUS, IMPRINT_CANARY_VERDICT,
    IMPRINT_DELTA_NLL_UB_UNATS,
};
use fabric_core::{HostSnapshot, SliceSummary, UnitRecord};
use fabric_graph::sovereign_lineage::{
    SovereignObservation, attach_sovereign_lineage_to_graph, build_sovereign_lineage,
    parse_json_attributes,
};
use fabric_graph::{CausalGraph, SovereignLineageReport};
use std::collections::BTreeMap;
use std::path::Path;

fn obs(ts: i64, corr: &str, domain: &str, attrs: Vec<(&str, &str)>) -> SovereignObservation {
    let mut attributes = BTreeMap::new();
    for (k, v) in attrs {
        attributes.insert(k.to_string(), v.to_string());
    }
    SovereignObservation {
        timestamp_ms: ts,
        correlation_id: corr.to_string(),
        domain: domain.to_string(),
        host: Some("fedora-blade".to_string()),
        slice: Some("sovereign.slice".to_string()),
        unit: Some("acumen.service".to_string()),
        attributes,
    }
}

#[test]
fn parse_json_attributes_extracts_strings_and_ignores_invalid_json() {
    let parsed = parse_json_attributes(
        r#"{"correlation_id":"corr-1","acumen.t2_hits":3,"hexcore.warrant_status":"granted"}"#,
    );
    assert_eq!(
        parsed.get("correlation_id").map(String::as_str),
        Some("corr-1")
    );
    assert_eq!(parsed.get("acumen.t2_hits").map(String::as_str), Some("3"));
    assert_eq!(
        parsed.get("hexcore.warrant_status").map(String::as_str),
        Some("granted")
    );

    let invalid = parse_json_attributes("{not-valid-json");
    assert!(invalid.is_empty());
}

#[test]
fn build_sovereign_lineage_joins_four_stages_deterministically_and_attaches_to_graph() {
    let lora_sha = "deadbeefcafe1234";
    let corr_a_obs = vec![
        obs(
            1_000,
            "corr-b-partial",
            "logs",
            vec![
                (ACUMEN_T0_HITS, "12"),
                (ACUMEN_T2_HITS, "1"),
                (ACUMEN_LORA_SHA256, "partialsha9999"),
            ],
        ),
        obs(
            1_010,
            "corr-a-complete",
            "traces",
            vec![
                ("nomos.gate", "G-02"),
                ("nomos.slice", "sovereign.slice"),
                (ACCELERATOR_CLOCK_MHZ, "1800"),
            ],
        ),
        obs(
            1_020,
            "corr-a-complete",
            "logs",
            vec![
                (ACUMEN_T0_HITS, "40"),
                (ACUMEN_T1_HITS, "5"),
                (ACUMEN_T2_HITS, "2"),
                (ACUMEN_TOP32_ENTROPY_UNATS, "1420000"),
                (ACUMEN_ROUTER_DISPERSION_PPM, "820000"),
                (ACUMEN_VSA_CYCLE_Q16, "65536"),
                (ACUMEN_LORA_SHA256, lora_sha),
                (ACUMEN_D8_HASH, "d8hash-001"),
            ],
        ),
        obs(
            1_030,
            "corr-a-complete",
            "logs",
            vec![
                (ACUMEN_LORA_SHA256, lora_sha),
                (IMPRINT_DELTA_NLL_UB_UNATS, "45000"),
                (IMPRINT_CANARY_VERDICT, "pass"),
            ],
        ),
        obs(
            1_040,
            "corr-a-complete",
            "logs",
            vec![
                (HEXCORE_WARRANT_STATUS, "granted"),
                (HEXCORE_VOC_ACTION, "admit"),
            ],
        ),
    ];

    let mut reversed_obs = corr_a_obs.clone();
    reversed_obs.reverse();

    let snapshot = HostSnapshot {
        timestamp_unix_ms: 1_050,
        hostname: "fedora-blade".into(),
        slices: vec![SliceSummary {
            slice_name: "sovereign.slice".into(),
            ..Default::default()
        }],
        units: vec![UnitRecord {
            name: "acumen.service".into(),
            slice: "sovereign.slice".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    let report_fwd: SovereignLineageReport = build_sovereign_lineage(&corr_a_obs, Some(&snapshot));
    let report_rev: SovereignLineageReport =
        build_sovereign_lineage(&reversed_obs, Some(&snapshot));

    let json_fwd = serde_json::to_value(&report_fwd).expect("SovereignLineageReport serializes");
    let json_rev = serde_json::to_value(&report_rev).expect("SovereignLineageReport serializes");
    assert_eq!(
        json_fwd, json_rev,
        "build_sovereign_lineage must be order-independent and deterministic"
    );

    let serialized = json_fwd.to_string();
    assert!(serialized.contains("corr-a-complete"));
    assert!(serialized.contains("corr-b-partial"));
    assert!(serialized.contains(lora_sha));

    // Verify deterministic ordering by correlation_id ("corr-a-complete" before "corr-b-partial").
    let pos_a = serialized.find("corr-a-complete").unwrap();
    let pos_b = serialized.find("corr-b-partial").unwrap();
    assert!(
        pos_a < pos_b,
        "expected correlation_ids sorted deterministically"
    );

    let mut graph = CausalGraph::from_snapshot(&snapshot, &[]);
    let nodes_before = graph.nodes().len();
    let edges_before = graph.edges().len();
    attach_sovereign_lineage_to_graph(&report_fwd, &mut graph);
    assert!(
        graph.nodes().len() > nodes_before,
        "attach_sovereign_lineage_to_graph must add sovereign nodes"
    );
    assert!(
        graph.edges().len() > edges_before,
        "attach_sovereign_lineage_to_graph must add sovereign causal edges"
    );
}

#[test]
fn sans_io_static_source_audit_for_wave8_modules() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("fabric-graph has workspace parent");

    let audited_files = [
        "fabric-core/src/fast_sketch.rs",
        "fabric-core/src/changepoint.rs",
        "fabric-core/src/attribution.rs",
        "fabric-graph/src/sovereign_lineage.rs",
    ];
    let forbidden_tokens = [
        "std::fs", "std::net", "std::env", "tokio::", "/tmp", "/dev/shm",
    ];

    for rel in audited_files {
        let full = workspace_root.join(rel);
        let content = std::fs::read_to_string(&full)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
        for token in forbidden_tokens {
            assert!(
                !content.contains(token),
                "Sans-I/O violation in {rel}: found forbidden token '{token}'"
            );
        }
    }
}
