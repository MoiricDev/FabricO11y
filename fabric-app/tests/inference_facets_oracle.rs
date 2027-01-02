//! Room-1 verifier oracle for `InferenceFacetProjector` and `fabric-core::conventions`.

use fabric_app::{FabricApp, InferenceFacetProjector, InferenceRuntimeSample, conventions};
use fabric_core::facet::{FACETS_SCHEMA, FacetEvent, SILENT_AFTER_MS, State, Worse};

fn base_sample(at_ms: i64) -> InferenceRuntimeSample {
    InferenceRuntimeSample {
        model: "deepseek-v4p1-flash-1214".into(),
        provider: "fireworks".into(),
        service_tier: "flex".into(),
        at_ms,
        tok_per_sec: 142.5,
        ttft_ms: 210.0,
        kv_cache_hit_pct: 78.5,
        zone2_pressure_pct: 41.0,
        capacity_retries: 0,
        harness_overhead_ms: 1.8,
        fast_path_within_budget: true,
        rate_limit_fault: false,
    }
}

#[test]
fn conventions_export_inference_string_and_numeric_keys() {
    assert_eq!(conventions::INFERENCE_PROVIDER, "inference.provider");
    assert_eq!(conventions::INFERENCE_MODEL, "inference.model");
    assert_eq!(
        conventions::INFERENCE_SERVICE_TIER,
        "inference.service_tier"
    );
    assert_eq!(conventions::INFERENCE_STOP_REASON, "inference.stop_reason");
    for key in [
        "inference.cache_hit_bps",
        "inference.reasoning_share_bps",
        "inference.ttft_ms",
        "inference.stream_ms",
        "inference.capacity_retries",
        "inference.embedding_dims",
        "tokens.billed_input",
        "tokens.cached_read",
        "tokens.billed_output",
        "tokens.reasoning",
        "hexcore.total_overhead_us",
    ] {
        assert!(
            conventions::NUMERIC.contains(&key),
            "missing numeric convention `{key}`"
        );
    }
}

#[test]
fn projector_emits_snapshot_delta_silence_resnapshot_and_state_escalations() {
    let mut projector = InferenceFacetProjector::new();

    // First sample emits a validated Snapshot with 6 ordered instruments.
    let first = projector
        .project_sample(&base_sample(1_000))
        .expect("first snapshot");
    let FacetEvent::Snapshot(snap) = first else {
        panic!("expected initial Snapshot, got {first:?}");
    };
    snap.validate().expect("snapshot must validate");
    assert_eq!(snap.schema, FACETS_SCHEMA);
    assert_eq!(snap.facets.len(), 6);
    assert_eq!(snap.facets[0].id, "tokens");
    assert!(snap.facets[0].hero);
    assert_eq!(snap.facets[0].unit, "tok/s");
    assert_eq!(snap.facets[1].id, "ttft");
    assert_eq!(snap.facets[1].worse, Some(Worse::High));
    assert_eq!(snap.facets[2].id, "kv_cache");
    assert_eq!(snap.facets[2].max, Some(100.0));
    assert_eq!(snap.facets[2].worse, Some(Worse::Low));
    assert_eq!(snap.facets[3].id, "context_pressure");
    assert_eq!(snap.facets[3].worse, Some(Worse::High));
    assert_eq!(snap.facets[4].id, "retries");
    assert_eq!(snap.facets[4].state, State::Ok);
    assert_eq!(snap.facets[5].id, "harness_overhead");
    assert_eq!(snap.facets[5].state, State::Ok);

    // Steady-state sample within 15s emits compact Delta with all 6 ids.
    let mut steady = base_sample(4_000);
    steady.tok_per_sec = 155.0;
    steady.kv_cache_hit_pct = 92.0;
    let second = projector.project_sample(&steady).expect("delta");
    let FacetEvent::Delta(delta) = second else {
        panic!("expected steady-state Delta, got {second:?}");
    };
    assert_eq!(delta.at_ms, 4_000);
    assert_eq!(delta.set.get("tokens"), Some(&155.0));
    assert_eq!(delta.set.get("kv_cache"), Some(&92.0));
    assert_eq!(delta.set.len(), 6);

    // Silence >= SILENT_AFTER_MS forces a fresh Snapshot.
    let after_silence = projector
        .project_sample(&base_sample(4_000 + SILENT_AFTER_MS))
        .expect("silence snapshot");
    assert!(
        matches!(after_silence, FacetEvent::Snapshot(_)),
        "expected Snapshot after silence window"
    );

    // Capacity retry escalates retries facet to Warn with non-empty note and forces Snapshot.
    let mut retrying = base_sample(4_000 + SILENT_AFTER_MS + 500);
    retrying.capacity_retries = 2;
    let retry_ev = projector.project_sample(&retrying).expect("retry snapshot");
    let FacetEvent::Snapshot(retry_snap) = retry_ev else {
        panic!("expected Snapshot on retry state transition");
    };
    retry_snap.validate().expect("retry snapshot valid");
    assert_eq!(retry_snap.facets[4].state, State::Warn);
    assert!(!retry_snap.facets[4].note.is_empty());

    // Terminal rate-limit fault escalates retries facet to Bad.
    let mut fault = base_sample(4_000 + SILENT_AFTER_MS + 1_000);
    fault.capacity_retries = 3;
    fault.rate_limit_fault = true;
    fault.fast_path_within_budget = false;
    let fault_ev = projector.project_sample(&fault).expect("fault snapshot");
    let FacetEvent::Snapshot(fault_snap) = fault_ev else {
        panic!("expected Snapshot on fault transition");
    };
    fault_snap.validate().expect("fault snapshot valid");
    assert_eq!(fault_snap.facets[4].state, State::Bad);
    assert_eq!(fault_snap.facets[5].state, State::Warn);
}

#[test]
fn facade_rejects_invalid_model_and_non_finite_readings() {
    let mut bad_model = base_sample(1);
    bad_model.model = "../evil".into();
    assert!(FabricApp::project_inference_facets(&bad_model).is_err());

    let mut bad_val = base_sample(1);
    bad_val.tok_per_sec = f64::NAN;
    assert!(FabricApp::project_inference_facets(&bad_val).is_err());

    let ok = FabricApp::project_inference_facets(&base_sample(1)).expect("valid facade snapshot");
    ok.validate().expect("facade snapshot validates");
    assert!(
        FabricApp::capabilities()
            .iter()
            .any(|c| c.id == "inference-facet-projector")
    );
}
