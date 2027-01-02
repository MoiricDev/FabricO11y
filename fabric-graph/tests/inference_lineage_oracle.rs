//! Room-1 verifier oracle for enriched `HexCoreStage` inference lineage joins.

use fabric_graph::{SovereignObservation, build_sovereign_lineage};
use std::collections::BTreeMap;

fn obs(ts: i64, cid: &str, domain: &str, attrs: &[(&str, &str)]) -> SovereignObservation {
    let mut attributes = BTreeMap::new();
    for &(k, v) in attrs {
        attributes.insert(k.to_owned(), v.to_owned());
    }
    SovereignObservation {
        timestamp_ms: ts,
        correlation_id: cid.to_owned(),
        domain: domain.to_owned(),
        host: None,
        slice: None,
        unit: None,
        attributes,
    }
}

#[test]
fn lineage_joins_inference_conventions_and_hexcore_turn_log_fields() {
    let observations = vec![
        obs(
            100,
            "corr-fw-1",
            "host",
            &[
                ("nomos.slice", "agent.slice"),
                ("verification.status", "ok"),
            ],
        ),
        obs(
            120,
            "corr-fw-1",
            "hexcore",
            &[
                ("inference.provider", "fireworks"),
                (
                    "inference.model",
                    "accounts/fireworks/models/deepseek-v4p1-flash-1214",
                ),
                ("inference.service_tier", "flex"),
                ("inference.cache_hit_bps", "8100"),
                ("inference.ttft_ms", "245.5"),
                ("inference.capacity_retries", "1"),
                ("inference.embedding_dims", "1024"),
                ("hexcore.warrant_status", "verified"),
                ("hexcore.total_overhead_us", "1450"),
                ("hexcore.fast_path_within_budget", "true"),
                ("tokens.total", "512"),
            ],
        ),
        obs(
            200,
            "corr-hx-log-2",
            "hexcore",
            &[
                ("provider", "fireworks"),
                ("model", "glm-5p3-flash"),
                ("service_tier", "spot"),
                ("cache_hit_bps", "6400"),
                ("ttft_ns", "180000000"),
                ("capacity_retries", "2"),
                ("tokens_billed_input", "300"),
                ("tokens_billed_output", "45"),
                ("hexcore_total_overhead_us", "980"),
                ("hexcore_within_fast_path_budget", "false"),
            ],
        ),
    ];

    let report = build_sovereign_lineage(&observations, None);
    assert_eq!(report.joined_correlations, 2);

    let c1 = report
        .chains
        .iter()
        .find(|c| c.correlation_id == "corr-fw-1")
        .expect("corr-fw-1");
    assert_eq!(c1.hexcore.provider.as_deref(), Some("fireworks"));
    assert_eq!(
        c1.hexcore.model.as_deref(),
        Some("accounts/fireworks/models/deepseek-v4p1-flash-1214")
    );
    assert_eq!(c1.hexcore.service_tier.as_deref(), Some("flex"));
    assert_eq!(c1.hexcore.cache_hit_bps, Some(8_100));
    assert_eq!(c1.hexcore.ttft_ms, Some(245.5));
    assert_eq!(c1.hexcore.capacity_retries, Some(1));
    assert_eq!(c1.hexcore.embedding_dims, Some(1_024));
    assert_eq!(c1.hexcore.total_overhead_us, Some(1_450));
    assert_eq!(c1.hexcore.fast_path_within_budget, Some(true));
    assert_eq!(c1.hexcore.turn_tokens, Some(512));

    let c2 = report
        .chains
        .iter()
        .find(|c| c.correlation_id == "corr-hx-log-2")
        .expect("corr-hx-log-2");
    assert_eq!(c2.hexcore.provider.as_deref(), Some("fireworks"));
    assert_eq!(c2.hexcore.model.as_deref(), Some("glm-5p3-flash"));
    assert_eq!(c2.hexcore.service_tier.as_deref(), Some("spot"));
    assert_eq!(c2.hexcore.cache_hit_bps, Some(6_400));
    assert_eq!(c2.hexcore.ttft_ms, Some(180.0));
    assert_eq!(c2.hexcore.capacity_retries, Some(2));
    assert_eq!(c2.hexcore.turn_tokens, Some(345));
    assert_eq!(c2.hexcore.total_overhead_us, Some(980));
    assert_eq!(c2.hexcore.fast_path_within_budget, Some(false));
}
