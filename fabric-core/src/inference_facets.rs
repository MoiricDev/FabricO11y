#![forbid(unsafe_code)]
//! Sans-I/O projector mapping turn-level inference metrics into `fabric.facets.v1` events.

use crate::facet::{FacetError, FacetEvent, FacetSet};
use std::collections::BTreeMap;

/// Normalized turn-level inference sample projected into `fabric.facets.v1`.
#[derive(Debug, Clone, PartialEq)]
pub struct InferenceRuntimeSample {
    pub model: String,
    pub provider: String,
    pub service_tier: String,
    pub at_ms: i64,
    pub tok_per_sec: f64,
    pub ttft_ms: f64,
    pub kv_cache_hit_pct: f64,
    pub zone2_pressure_pct: f64,
    pub capacity_retries: u32,
    pub harness_overhead_ms: f64,
    pub fast_path_within_budget: bool,
    pub rate_limit_fault: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ModelFacetCursor {
    last_at_ms: i64,
    retry_state: u8,
    overhead_state: u8,
    note: String,
}

/// Deterministic Sans-I/O state machine deciding `Snapshot` vs `Delta` emission per model.
#[derive(Debug, Clone, Default)]
pub struct InferenceFacetProjector {
    cursors: BTreeMap<String, ModelFacetCursor>,
}

impl InferenceFacetProjector {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn project_sample(
        &mut self,
        _sample: &InferenceRuntimeSample,
    ) -> Result<FacetEvent, FacetError> {
        let _ = &self.cursors;
        Err(FacetError("unimplemented".into()))
    }

    pub fn project_snapshot(
        _sample: &InferenceRuntimeSample,
    ) -> Result<FacetSet, FacetError> {
        Err(FacetError("unimplemented".into()))
    }
}
