#![no_std]
#![forbid(unsafe_code)]
//! `#![no_std]` + `alloc` hexagonal driven ports for FabricO11y.
//!
//! Each port trait performs a single domain operation with pure domain DTOs:
//! zero `arrow`, zero `serde`, zero standard-library I/O, and zero ambient runtime dependencies.

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Domain-level error returned by FabricO11y driven ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortError {
    InvalidInput(String),
    VerificationFailed(String),
    CapacityExceeded,
    NotFound(String),
    Unavailable(String),
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            Self::VerificationFailed(msg) => write!(f, "verification failed: {msg}"),
            Self::CapacityExceeded => f.write_str("admission capacity exceeded"),
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
            Self::Unavailable(msg) => write!(f, "port unavailable: {msg}"),
        }
    }
}

impl core::error::Error for PortError {}

/// Classification of an ingested Signet provenance receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptKind {
    TeacherCouncil,
    FoundrySaturation,
}

/// Verified domain receipt record handed across [`ReceiptIngestPort`].
#[derive(Debug, Clone, PartialEq)]
pub struct IngestedReceiptRecord {
    pub kind: ReceiptKind,
    pub version: u32,
    pub receipt_sha256: [u8; 32],
    pub artifact_sha256: [u8; 32],
    pub verdict: String,
    pub healthy: bool,
    pub timestamp_ns: Option<u64>,
    pub achieved_tflops: Option<f64>,
    pub hbm_bw_gbps: Option<f64>,
    pub active_vram_bytes: Option<u64>,
    pub energy_microjoules: Option<u64>,
    pub tokens_processed: Option<u64>,
    pub vote_count: Option<u32>,
}

/// Receipt persistence acknowledgement returned by [`ReceiptIngestPort`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptIngestAck {
    pub receipt_sha256: [u8; 32],
    pub stored_seq: u64,
    pub duplicate: bool,
}

/// Single-operation driven port for persisting verified Signet receipts.
pub trait ReceiptIngestPort {
    /// Atomically records one verified receipt (`O(1)` port call; retries live in core/app).
    fn record_receipt(
        &mut self,
        receipt: &IngestedReceiptRecord,
    ) -> Result<ReceiptIngestAck, PortError>;
}

/// Pure metric sample returned by [`FleetTelemetryPort`].
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryMetricSample {
    pub timestamp_ms: i64,
    pub name: String,
    pub value: f64,
    pub slice: String,
}

/// Single-operation query request for fleet telemetry observations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetTelemetryQuery {
    pub since_ms: Option<i64>,
    pub correlation_id: Option<String>,
    pub limit: usize,
}

/// Bounded fleet telemetry page returned by [`FleetTelemetryPort`].
#[derive(Debug, Clone, PartialEq)]
pub struct FleetTelemetryPage {
    pub metrics: Vec<TelemetryMetricSample>,
    pub total_matched: usize,
}

/// Single-operation driven port for reading fleet telemetry observations.
pub trait FleetTelemetryPort {
    /// Fetches a bounded page of fleet telemetry observations.
    fn fetch_telemetry(&self, query: &FleetTelemetryQuery)
    -> Result<FleetTelemetryPage, PortError>;
}

/// Single-operation anomaly/drift evaluation request.
#[derive(Debug, Clone, PartialEq)]
pub struct DriftEvaluationRequest {
    pub target: String,
    pub baseline_samples: Vec<f64>,
    pub current_samples: Vec<f64>,
    pub cu_ceiling: f64,
}

/// Structured anomaly/drift evaluation outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct DriftEvaluationOutcome {
    pub target: String,
    pub p95_current: Option<f64>,
    pub regime_shift_detected: bool,
    pub max_z_score: f64,
    pub healthy: bool,
    pub summary: String,
}

/// Single-operation driven port for anomaly and drift evaluation.
pub trait DriftEvaluationPort {
    /// Evaluates anomaly and drift signals for one target window.
    fn evaluate_drift(
        &self,
        request: &DriftEvaluationRequest,
    ) -> Result<DriftEvaluationOutcome, PortError>;
}

/// Request for a single columnar telemetry query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnarQueryRequest {
    pub domain: String,
    pub since_ms: Option<i64>,
    pub where_clauses: Vec<String>,
    pub limit: usize,
}

/// Summary outcome of a single columnar query execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnarQuerySummary {
    pub domain: String,
    pub compiled_sql: String,
    pub row_count: usize,
}

/// Request for a single causal lineage traversal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageQueryRequest {
    pub target: String,
    pub max_depth: usize,
}

/// Summary outcome of a causal lineage traversal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageQuerySummary {
    pub target: String,
    pub matched_roots: usize,
    pub node_count: usize,
    pub edge_count: usize,
}

/// Single-operation driven port for columnar query and sovereign lineage execution.
pub trait TelemetryQueryPort {
    /// Executes one bounded columnar query.
    fn execute_columnar_query(
        &self,
        request: &ColumnarQueryRequest,
    ) -> Result<ColumnarQuerySummary, PortError>;

    /// Executes one bounded causal lineage traversal.
    fn query_lineage(
        &self,
        request: &LineageQueryRequest,
    ) -> Result<LineageQuerySummary, PortError>;
}

/// Pure `#![no_std]` DTO carrying turn-level inference metrics for facet projection.
#[derive(Debug, Clone, PartialEq)]
pub struct InferenceTurnReading {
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

/// Single-operation driven port projecting inference turn metrics into serialized `fabric.facets.v1` JSON.
pub trait InferenceFacetProjectionPort {
    fn project_turn_facet_json(
        &mut self,
        reading: &InferenceTurnReading,
    ) -> Result<String, PortError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn port_error_formats_cleanly_in_no_std() {
        assert_eq!(
            PortError::CapacityExceeded.to_string(),
            "admission capacity exceeded"
        );
        assert!(
            PortError::VerificationFailed("digest mismatch".into())
                .to_string()
                .contains("digest mismatch")
        );
    }
}
