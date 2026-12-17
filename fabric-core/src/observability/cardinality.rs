#![forbid(unsafe_code)]
//! Invariant 5: Bounded TSDB Cardinality Boundary Guard.
//!
//! Permits only bounded TSDB labels and hard-rejects all 12 unbounded
//! attributes (routing them strictly to traces/logs/exemplars).

use super::ObservabilityError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum active `prompt_version` values permitted in TSDB labels.
pub const MAX_ACTIVE_PROMPT_VERSIONS: usize = 20;

/// Strict upper bound (`< 50`) for `tenant_id` in TSDB labels.
pub const MAX_TENANT_ID_CARDINALITY: usize = 50;

/// Bounded TSDB label keys allowed by the v1.0.0 specification.
pub const ALLOWED_TSDB_LABELS: &[&str] = &[
    "env",
    "service",
    "region",
    "perspective",
    "az",
    "tier",
    "model_id",
    "prompt_version",
    "status_class",
    "tenant_id",
];

/// Unbounded attributes hard-rejected from TSDB labels and routed to traces/logs/exemplars.
pub const FORBIDDEN_TSDB_ATTRIBUTES: &[&str] = &[
    "trace_id",
    "span_id",
    "request_id",
    "session_id",
    "user_id",
    "host_ip",
    "pod_uid",
    "container_id",
    "prompt_hash",
    "tool_args",
    "raw_error_message",
];

/// Split routing result separating bounded TSDB labels from unbounded exemplar/trace attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExemplarRoute {
    pub tsdb_labels: BTreeMap<String, String>,
    pub trace_exemplar_attributes: BTreeMap<String, String>,
}

/// Stateful cardinality boundary guard (`O(K log C)` per label set).
#[derive(Debug, Clone, Default)]
pub struct CardinalityGuard {
    active_prompt_versions: BTreeSet<String>,
    active_tenants: BTreeSet<String>,
    rejected_writes: u64,
}

impl CardinalityGuard {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn rejected_writes(&self) -> u64 {
        self.rejected_writes
    }

    /// Strictly validates a TSDB label set against Invariant 5.
    ///
    /// Rejects any forbidden unbounded attribute, any non-allowlisted key,
    /// `prompt_version` beyond 20 active values, and `tenant_id` at `>= 50` active values.
    pub fn validate_tsdb_labels(
        &mut self,
        labels: &BTreeMap<String, String>,
    ) -> Result<(), ObservabilityError> {
        for (key, value) in labels {
            if FORBIDDEN_TSDB_ATTRIBUTES.contains(&key.as_str()) {
                self.rejected_writes = self.rejected_writes.saturating_add(1);
                return Err(ObservabilityError::invariant(
                    "obs-forbidden-cardinality-attribute",
                    format!(
                        "attribute `{key}` is forbidden in TSDB labels; route to traces/logs/exemplars"
                    ),
                ));
            }
            if !ALLOWED_TSDB_LABELS.contains(&key.as_str()) {
                self.rejected_writes = self.rejected_writes.saturating_add(1);
                return Err(ObservabilityError::invariant(
                    "obs-unallowed-tsdb-label",
                    format!("label `{key}` is not in the bounded TSDB allowlist"),
                ));
            }
            if key == "prompt_version"
                && !self.active_prompt_versions.contains(value)
                && self.active_prompt_versions.len() >= MAX_ACTIVE_PROMPT_VERSIONS
            {
                self.rejected_writes = self.rejected_writes.saturating_add(1);
                return Err(ObservabilityError::invariant(
                    "obs-prompt-version-cap-exceeded",
                    format!(
                        "prompt_version exceeds max {MAX_ACTIVE_PROMPT_VERSIONS} active values"
                    ),
                ));
            }
            if key == "tenant_id"
                && !self.active_tenants.contains(value)
                && self.active_tenants.len() + 1 >= MAX_TENANT_ID_CARDINALITY
            {
                self.rejected_writes = self.rejected_writes.saturating_add(1);
                return Err(ObservabilityError::invariant(
                    "obs-tenant-cardinality-exceeded",
                    format!("tenant_id cardinality must remain < {MAX_TENANT_ID_CARDINALITY}"),
                ));
            }
        }

        if let Some(pv) = labels.get("prompt_version") {
            self.active_prompt_versions.insert(pv.clone());
        }
        if let Some(tid) = labels.get("tenant_id") {
            self.active_tenants.insert(tid.clone());
        }
        Ok(())
    }

    /// Splits a mixed telemetry attribute bag into bounded TSDB labels and
    /// trace/log/exemplar attributes without dropping correlation context.
    pub fn route_attributes(&mut self, attrs: &BTreeMap<String, String>) -> ExemplarRoute {
        let mut tsdb_labels = BTreeMap::new();
        let mut trace_exemplar_attributes = BTreeMap::new();

        for (k, v) in attrs {
            if FORBIDDEN_TSDB_ATTRIBUTES.contains(&k.as_str())
                || !ALLOWED_TSDB_LABELS.contains(&k.as_str())
            {
                trace_exemplar_attributes.insert(k.clone(), v.clone());
                continue;
            }
            if k == "prompt_version"
                && !self.active_prompt_versions.contains(v)
                && self.active_prompt_versions.len() >= MAX_ACTIVE_PROMPT_VERSIONS
            {
                trace_exemplar_attributes.insert(k.clone(), v.clone());
                continue;
            }
            if k == "tenant_id"
                && !self.active_tenants.contains(v)
                && self.active_tenants.len() + 1 >= MAX_TENANT_ID_CARDINALITY
            {
                trace_exemplar_attributes.insert(k.clone(), v.clone());
                continue;
            }
            if k == "prompt_version" {
                self.active_prompt_versions.insert(v.clone());
            } else if k == "tenant_id" {
                self.active_tenants.insert(v.clone());
            }
            tsdb_labels.insert(k.clone(), v.clone());
        }

        ExemplarRoute {
            tsdb_labels,
            trace_exemplar_attributes,
        }
    }
}
