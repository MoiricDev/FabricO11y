//! Lightweight Sans-I/O evidence contracts shared by producers and consumers.
pub mod application_result;
pub mod attempt_observation;
pub mod capture_policy;
pub mod durable_snapshot;
pub mod evidence_manifest;
pub mod frontier;
pub mod issuer;
pub mod issuer_review;
pub mod snapshot;
pub mod worker_segment;

pub use application_result::{
    ApplicationPayloadDigest, ApplicationResult, ApplicationResultError, ReportScope,
};

/// Computes a FIPS-180-4 SHA-256 digest over `bytes` (`O(n)` time, `O(1)` space).
#[must_use]
pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    <[u8; 32]>::from(Sha256::digest(bytes))
}
