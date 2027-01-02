#![forbid(unsafe_code)]
//! Sans-I/O projector mapping turn-level inference metrics into `fabric.facets.v1` events.
//!
//! Time complexity: `O(log M)` cursor lookup + `O(F)` (`F = 6`) facet construction/validation per sample.
//! Space complexity: `O(M)` bounded cursor state for `M` active models.
//! Driving complexity lower: replacing `BTreeMap<String, ModelFacetCursor>` with a fixed `M <= 16`
//! inline slot table indexed by pre-hashed `u64` model ID reaches `O(1)` time and `0 B` steady-state heap.

use crate::facet::{
    FACETS_SCHEMA, Facet, FacetDelta, FacetError, FacetEvent, FacetSet, SILENT_AFTER_MS, State,
    Worse,
};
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

/// Maximum active model cursors retained in [`InferenceFacetProjector`] before evicting the oldest.
pub const MAX_CURSOR_MODELS: usize = 16;

/// Deterministic Sans-I/O state machine deciding `Snapshot` vs `Delta` emission per model.
#[derive(Debug, Clone, Default)]
pub struct InferenceFacetProjector {
    cursors: BTreeMap<String, ModelFacetCursor>,
}

fn require_non_negative(id: &str, value: f64) -> Result<f64, FacetError> {
    if !value.is_finite() || value < 0.0 {
        return Err(FacetError(format!(
            "{id}: value must be a non-negative number"
        )));
    }
    Ok(value)
}

fn clamp_pct(id: &str, value: f64) -> Result<f64, FacetError> {
    if !value.is_finite() {
        return Err(FacetError(format!("{id}: value must be a number")));
    }
    Ok(value.clamp(0.0, 100.0))
}

const fn state_code(state: State) -> u8 {
    match state {
        State::Ok => 0,
        State::Warn => 1,
        State::Bad => 2,
    }
}

fn clean_note(raw: &str) -> String {
    crate::sanitize_terminal_text(raw)
        .chars()
        .take(160)
        .collect()
}

fn non_empty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.trim().is_empty() {
        fallback
    } else {
        value
    }
}

impl InferenceFacetProjector {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn project_sample(
        &mut self,
        sample: &InferenceRuntimeSample,
    ) -> Result<FacetEvent, FacetError> {
        let set = Self::project_snapshot(sample)?;
        let (retry_state, overhead_state, combined_note) = match set.facets.as_slice() {
            [_, _, _, _, retries, overhead] => (
                state_code(retries.state),
                state_code(overhead.state),
                format!("{}\x1f{}", retries.note, overhead.note),
            ),
            _ => return Err(FacetError("unexpected projected facet count".into())),
        };
        let (needs_snapshot, out_of_order) = match self.cursors.get(&set.model) {
            None => (true, false),
            Some(cursor) if sample.at_ms < cursor.last_at_ms => (true, true),
            Some(cursor) => (
                sample.at_ms.saturating_sub(cursor.last_at_ms) >= SILENT_AFTER_MS
                    || cursor.retry_state != retry_state
                    || cursor.overhead_state != overhead_state
                    || cursor.note != combined_note,
                false,
            ),
        };
        if !out_of_order {
            if !self.cursors.contains_key(&set.model) && self.cursors.len() >= MAX_CURSOR_MODELS {
                if let Some(oldest_key) = self
                    .cursors
                    .iter()
                    .min_by_key(|(_, c)| c.last_at_ms)
                    .map(|(k, _)| k.clone())
                {
                    self.cursors.remove(&oldest_key);
                }
            }
            self.cursors.insert(
                set.model.clone(),
                ModelFacetCursor {
                    last_at_ms: sample.at_ms,
                    retry_state,
                    overhead_state,
                    note: combined_note,
                },
            );
        }
        if needs_snapshot {
            Ok(FacetEvent::Snapshot(set))
        } else {
            let values = set
                .facets
                .into_iter()
                .map(|facet| (facet.id, facet.value))
                .collect();
            Ok(FacetEvent::Delta(FacetDelta {
                model: set.model,
                at_ms: set.at_ms,
                set: values,
            }))
        }
    }

    pub fn project_snapshot(sample: &InferenceRuntimeSample) -> Result<FacetSet, FacetError> {
        let tok_per_sec = require_non_negative("tokens", sample.tok_per_sec)?;
        let ttft_ms = require_non_negative("ttft", sample.ttft_ms)?;
        let harness_overhead_ms =
            require_non_negative("harness_overhead", sample.harness_overhead_ms)?;
        let kv_cache = clamp_pct("kv_cache", sample.kv_cache_hit_pct)?;
        let context_pressure = clamp_pct("context_pressure", sample.zone2_pressure_pct)?;
        let provider = non_empty_or(&sample.provider, "unknown");
        let tier = non_empty_or(&sample.service_tier, "default");

        let retry_state = if sample.rate_limit_fault {
            State::Bad
        } else if sample.capacity_retries > 0 {
            State::Warn
        } else {
            State::Ok
        };
        let retry_word = if sample.capacity_retries == 1 {
            "retry"
        } else {
            "retries"
        };
        let retry_note = match retry_state {
            State::Bad => clean_note(&format!(
                "rate-limit fault on {provider} ({tier}) after {} {retry_word}",
                sample.capacity_retries
            )),
            State::Warn => clean_note(&format!(
                "{} capacity {retry_word} on {provider} ({tier})",
                sample.capacity_retries
            )),
            State::Ok => String::new(),
        };

        let overhead_state = if sample.fast_path_within_budget {
            State::Ok
        } else {
            State::Warn
        };
        let overhead_note = if sample.fast_path_within_budget {
            String::new()
        } else {
            clean_note(&format!(
                "gate0 overhead {:.1} ms exceeded fast-path budget on {provider} ({tier})",
                sample.harness_overhead_ms
            ))
        };

        let set = FacetSet {
            schema: FACETS_SCHEMA.into(),
            model: sample.model.clone(),
            at_ms: sample.at_ms,
            facets: vec![
                Facet {
                    id: "tokens".into(),
                    label: "writing".into(),
                    value: tok_per_sec,
                    unit: "tok/s".into(),
                    max: None,
                    usual: None,
                    worse: None,
                    state: State::Ok,
                    note: String::new(),
                    hero: true,
                    show: None,
                },
                Facet {
                    id: "ttft".into(),
                    label: "first token".into(),
                    value: ttft_ms,
                    unit: "ms".into(),
                    max: None,
                    usual: None,
                    worse: Some(Worse::High),
                    state: State::Ok,
                    note: String::new(),
                    hero: false,
                    show: None,
                },
                Facet {
                    id: "kv_cache".into(),
                    label: "prefix cache".into(),
                    value: kv_cache,
                    unit: "%".into(),
                    max: Some(100.0),
                    usual: None,
                    worse: Some(Worse::Low),
                    state: State::Ok,
                    note: String::new(),
                    hero: false,
                    show: None,
                },
                Facet {
                    id: "context_pressure".into(),
                    label: "zone2 pressure".into(),
                    value: context_pressure,
                    unit: "%".into(),
                    max: Some(100.0),
                    usual: None,
                    worse: Some(Worse::High),
                    state: State::Ok,
                    note: String::new(),
                    hero: false,
                    show: None,
                },
                Facet {
                    id: "retries".into(),
                    label: "capacity retries".into(),
                    value: f64::from(sample.capacity_retries),
                    unit: String::new(),
                    max: None,
                    usual: None,
                    worse: Some(Worse::High),
                    state: retry_state,
                    note: retry_note,
                    hero: false,
                    show: None,
                },
                Facet {
                    id: "harness_overhead".into(),
                    label: "gate0 overhead".into(),
                    value: harness_overhead_ms,
                    unit: "ms".into(),
                    max: None,
                    usual: None,
                    worse: Some(Worse::High),
                    state: overhead_state,
                    note: overhead_note,
                    hero: false,
                    show: None,
                },
            ],
        };
        set.validate()?;
        Ok(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at_ms: i64) -> InferenceRuntimeSample {
        InferenceRuntimeSample {
            model: "test-model".into(),
            provider: "fireworks".into(),
            service_tier: "flex".into(),
            at_ms,
            tok_per_sec: 120.0,
            ttft_ms: 180.0,
            kv_cache_hit_pct: 80.0,
            zone2_pressure_pct: 35.0,
            capacity_retries: 0,
            harness_overhead_ms: 1.5,
            fast_path_within_budget: true,
            rate_limit_fault: false,
        }
    }

    #[test]
    fn rejects_non_finite_percentages_before_clamping() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut s = sample(100);
            s.kv_cache_hit_pct = bad;
            assert!(InferenceFacetProjector::project_snapshot(&s).is_err());

            let mut s2 = sample(100);
            s2.zone2_pressure_pct = bad;
            assert!(InferenceFacetProjector::project_snapshot(&s2).is_err());
        }
    }

    #[test]
    fn sanitizes_and_bounds_diagnostic_notes() {
        let mut s = sample(100);
        s.provider = format!("bad\x1b[31m{}", "x".repeat(200));
        s.capacity_retries = 2;
        s.fast_path_within_budget = false;
        let snap = InferenceFacetProjector::project_snapshot(&s).expect("sanitized snapshot");
        snap.validate().expect("sanitized snapshot validates");
        assert!(snap.facets[4].note.chars().count() <= 160);
        assert!(snap.facets[5].note.chars().count() <= 160);
    }
}
