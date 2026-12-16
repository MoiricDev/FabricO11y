//! Sans-I/O decoder and verifier for Signet `SGNTSAT\0` foundry saturation receipts,
//! `SGNTCOUN` teacher council receipts, and canonical Signet JSON receipt payloads.
//!
//! Wire layouts and SHA-256 digests match `signet-kernel::telemetry::{council, saturation}`
//! byte-for-byte with zero filesystem, socket, or async dependencies.

use crate::fleet_engram::{EnergyMicroJoules, FleetEngramSample};
use fabric_evidence::sha256_bytes;
use serde::{Deserialize, Serialize};
use std::fmt;

/// 8-byte magic header for signed Signet teacher council receipts.
pub const COUNCIL_RECEIPT_MAGIC: &[u8; 8] = b"SGNTCOUN";
/// 8-byte magic header for signed Signet foundry saturation receipts.
pub const SATURATION_RECEIPT_MAGIC: &[u8; 8] = b"SGNTSAT\0";
/// Fixed byte length of a binary `SGNTSAT\0` frame.
pub const SATURATION_RECEIPT_BYTES: usize = 160;
/// Maximum byte length of a `SGNTCOUN` or JSON receipt payload (`1 MiB`).
pub const MAX_RECEIPT_BYTES: usize = 1_048_576;

const SAT_BODY_LEN: usize = 128;
const COUN_HEADER_LEN: usize = 104;
const COUN_VOTE_LEN: usize = 72;
const TRAILER_LEN: usize = 32;
const ROOFLINE_MIN_UTIL_BPS: u16 = 3_500;
const LARGE_GPU_VRAM_THRESHOLD_BYTES: u64 = 80_000_000_000;
const LARGE_GPU_ACTIVE_VRAM_FLOOR_BYTES: u64 = 45_000_000_000;

/// Verification or decoding failure for an incoming Signet receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignetReceiptError {
    pub code: &'static str,
    pub message: String,
}

impl SignetReceiptError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for SignetReceiptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for SignetReceiptError {}

/// Verified structured summary of an ingested Signet receipt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SignetReceiptSummary {
    pub format: String,
    pub kind: String,
    pub verified: bool,
    pub version: u32,
    pub receipt_sha256: String,
    pub artifact_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_corpus_sha256: Option<String>,
    pub verdict: String,
    pub healthy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_profile_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_secs: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub achieved_tflops: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hbm_bw_gbps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute_util_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hbm_util_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_vram_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_vram_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_microjoules: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_joules: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_processed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vote_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_votes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected_votes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abstain_votes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_quorum: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_threshold_bps: Option<u16>,
}

impl SignetReceiptSummary {
    /// Decodes the verified 32-byte `receipt_sha256` digest (`O(1)`).
    #[must_use]
    pub fn receipt_sha256_bytes(&self) -> Option<[u8; 32]> {
        decode_hex_32(&self.receipt_sha256).ok()
    }

    /// Decodes the 32-byte workload or candidate artifact digest (`O(1)`).
    #[must_use]
    pub fn artifact_sha256_bytes(&self) -> Option<[u8; 32]> {
        decode_hex_32(&self.artifact_sha256).ok()
    }

    /// Projects a foundry saturation receipt into a [`FleetEngramSample`] (`O(1)`).
    #[must_use]
    pub fn to_fleet_engram_sample(&self, timestamp_ms: i64) -> Option<FleetEngramSample> {
        if self.kind != "foundry_saturation" {
            return None;
        }
        let sample = FleetEngramSample {
            timestamp_ms,
            foundry_achieved_tflops: self.achieved_tflops,
            foundry_hbm_bw_gbps: self.hbm_bw_gbps,
            foundry_vram_active_bytes: self.active_vram_bytes,
            energy_joules_per_verified_task_uj: self.energy_microjoules,
            ..Default::default()
        };
        sample.has_any().then_some(sample)
    }
}

/// Decodes and cryptographically verifies a Signet `SGNTSAT\0`, `SGNTCOUN`, or JSON receipt.
///
/// Complexity: `O(N)` time and `O(N)` auxiliary space where `N = raw.len() <= 1 MiB`.
pub fn decode_signet_receipt(raw: &[u8]) -> Result<SignetReceiptSummary, SignetReceiptError> {
    if raw.is_empty() {
        return Err(SignetReceiptError::new(
            "empty-input",
            "receipt input is empty",
        ));
    }
    if raw.len() > MAX_RECEIPT_BYTES {
        return Err(SignetReceiptError::new(
            "exceeds-max-bytes",
            format!(
                "receipt length {} exceeds maximum {} bytes",
                raw.len(),
                MAX_RECEIPT_BYTES
            ),
        ));
    }
    if raw.starts_with(SATURATION_RECEIPT_MAGIC) {
        return decode_binary_saturation(raw);
    }
    if raw.starts_with(COUNCIL_RECEIPT_MAGIC) {
        return decode_binary_council(raw);
    }
    let trimmed = trim_ascii_bytes(raw);
    if trimmed.starts_with(b"{") {
        return decode_json_receipt(trimmed);
    }
    Err(SignetReceiptError::new(
        "unrecognized-format",
        "unrecognized receipt format: expected SGNTSAT\\0, SGNTCOUN, or Signet JSON object",
    ))
}

fn trim_ascii_bytes(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |idx| idx + 1);
    &bytes[start..end]
}

fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn hex_lower(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex_bytes(raw: &str) -> Result<Vec<u8>, SignetReceiptError> {
    let trimmed = raw.trim().strip_prefix("0x").unwrap_or(raw.trim());
    if !trimmed.len().is_multiple_of(2) {
        return Err(SignetReceiptError::new(
            "invalid-hex",
            "hex string must have even length",
        ));
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    for pair in trimmed.as_bytes().as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, SignetReceiptError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(SignetReceiptError::new(
            "invalid-hex",
            format!("invalid hex digit byte 0x{b:02x}"),
        )),
    }
}

fn decode_hex_32(raw: &str) -> Result<[u8; 32], SignetReceiptError> {
    let bytes = decode_hex_bytes(raw)?;
    if bytes.len() != 32 {
        return Err(SignetReceiptError::new(
            "invalid-digest-length",
            format!(
                "expected 32-byte SHA-256 hex digest, got {} bytes",
                bytes.len()
            ),
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn read_u16_le(buf: &[u8], offset: usize) -> Result<u16, SignetReceiptError> {
    let slice = buf
        .get(offset..offset + 2)
        .ok_or_else(|| SignetReceiptError::new("truncated", "unexpected EOF reading u16"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Result<u32, SignetReceiptError> {
    let slice = buf
        .get(offset..offset + 4)
        .ok_or_else(|| SignetReceiptError::new("truncated", "unexpected EOF reading u32"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(buf: &[u8], offset: usize) -> Result<u64, SignetReceiptError> {
    let slice = buf
        .get(offset..offset + 8)
        .ok_or_else(|| SignetReceiptError::new("truncated", "unexpected EOF reading u64"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_sha256(buf: &[u8], offset: usize) -> Result<[u8; 32], SignetReceiptError> {
    let slice = buf
        .get(offset..offset + 32)
        .ok_or_else(|| SignetReceiptError::new("truncated", "unexpected EOF reading sha256"))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(slice);
    Ok(out)
}

fn ratio_bps(achieved: u64, peak: u64) -> u16 {
    if peak == 0 {
        return 0;
    }
    let bps = (u128::from(achieved) * 10_000) / u128::from(peak);
    bps.min(10_000) as u16
}

fn expected_saturation_verdict(
    compute_util_bps: u16,
    hbm_util_bps: u16,
    active_vram_bytes: u64,
    total_vram_bytes: u64,
    tokens_processed: u64,
) -> u8 {
    let meets_compute = compute_util_bps >= ROOFLINE_MIN_UTIL_BPS;
    let meets_hbm = hbm_util_bps >= ROOFLINE_MIN_UTIL_BPS;
    let meets_large_vram = total_vram_bytes >= LARGE_GPU_VRAM_THRESHOLD_BYTES
        && active_vram_bytes >= LARGE_GPU_ACTIVE_VRAM_FLOOR_BYTES;
    if tokens_processed > 0 && (meets_compute || meets_hbm || meets_large_vram) {
        0 // Saturated
    } else {
        1 // Underutilized
    }
}

fn saturation_verdict_str(code: u8) -> Result<&'static str, SignetReceiptError> {
    match code {
        0 => Ok("saturated"),
        1 => Ok("underutilized"),
        2 => Ok("aborted"),
        _ => Err(SignetReceiptError::new(
            "invalid-verdict",
            format!("unknown saturation verdict byte {code}"),
        )),
    }
}

fn council_verdict_str(code: u8) -> Result<&'static str, SignetReceiptError> {
    match code {
        0 => Ok("approved"),
        1 => Ok("rejected"),
        2 => Ok("abstain"),
        _ => Err(SignetReceiptError::new(
            "invalid-verdict",
            format!("unknown council verdict byte {code}"),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_saturation_fields(
    version: u32,
    flags: u32,
    workload_sha256: [u8; 32],
    gpu_profile_id: u32,
    window_secs: u32,
    achieved_gflops: u64,
    peak_gflops: u64,
    achieved_hbm_mb_s: u64,
    peak_hbm_mb_s: u64,
    active_vram_bytes: u64,
    total_vram_bytes: u64,
    energy_uj: u64,
    tokens_processed: u64,
    verdict_code: u8,
    receipt_sha256: [u8; 32],
    format: &str,
) -> Result<SignetReceiptSummary, SignetReceiptError> {
    if version != 1 {
        return Err(SignetReceiptError::new(
            "unsupported-version",
            format!("unsupported saturation receipt version {version}"),
        ));
    }
    if flags != 0 {
        return Err(SignetReceiptError::new(
            "nonzero-flags",
            "saturation receipt flags must be zero",
        ));
    }
    if workload_sha256 == [0u8; 32]
        || gpu_profile_id == 0
        || window_secs == 0
        || peak_gflops == 0
        || peak_hbm_mb_s == 0
        || total_vram_bytes == 0
    {
        return Err(SignetReceiptError::new(
            "invalid-receipt",
            "saturation receipt contains zero workload digest or zero capacity field",
        ));
    }
    if achieved_gflops > peak_gflops
        || achieved_hbm_mb_s > peak_hbm_mb_s
        || active_vram_bytes > total_vram_bytes
    {
        return Err(SignetReceiptError::new(
            "out-of-bounds",
            "saturation achieved measurement exceeds peak capacity",
        ));
    }
    let compute_util_bps = ratio_bps(achieved_gflops, peak_gflops);
    let hbm_util_bps = ratio_bps(achieved_hbm_mb_s, peak_hbm_mb_s);
    match verdict_code {
        2 => {
            if tokens_processed != 0 {
                return Err(SignetReceiptError::new(
                    "invalid-verdict",
                    "aborted saturation receipt must have tokens_processed == 0",
                ));
            }
        }
        0 | 1 => {
            let expected = expected_saturation_verdict(
                compute_util_bps,
                hbm_util_bps,
                active_vram_bytes,
                total_vram_bytes,
                tokens_processed,
            );
            if verdict_code != expected {
                return Err(SignetReceiptError::new(
                    "verdict-mismatch",
                    "saturation verdict disagrees with roofline gate",
                ));
            }
        }
        _ => return Err(saturation_verdict_str(verdict_code).unwrap_err()),
    }
    let verdict = saturation_verdict_str(verdict_code)?;
    let energy = EnergyMicroJoules::from_microjoules(energy_uj);
    Ok(SignetReceiptSummary {
        format: format.to_owned(),
        kind: "foundry_saturation".into(),
        verified: true,
        version,
        receipt_sha256: hex_lower(&receipt_sha256),
        artifact_sha256: hex_lower(&workload_sha256),
        prompt_corpus_sha256: None,
        verdict: verdict.into(),
        healthy: verdict_code == 0,
        timestamp_ns: None,
        gpu_profile_id: Some(gpu_profile_id),
        window_secs: Some(window_secs),
        achieved_tflops: Some((achieved_gflops as f64) / 1_000.0),
        hbm_bw_gbps: Some((achieved_hbm_mb_s as f64) / 1_000.0),
        compute_util_bps: Some(compute_util_bps),
        hbm_util_bps: Some(hbm_util_bps),
        active_vram_bytes: Some(active_vram_bytes),
        total_vram_bytes: Some(total_vram_bytes),
        energy_microjoules: Some(energy_uj),
        energy_joules: Some(energy.as_joules_f64()),
        tokens_processed: Some(tokens_processed),
        vote_count: None,
        approved_votes: None,
        rejected_votes: None,
        abstain_votes: None,
        min_quorum: None,
        approval_threshold_bps: None,
    })
}

fn decode_binary_saturation(bytes: &[u8]) -> Result<SignetReceiptSummary, SignetReceiptError> {
    if bytes.len() != SATURATION_RECEIPT_BYTES {
        return Err(SignetReceiptError::new(
            "invalid-length",
            format!(
                "SGNTSAT frame must be exactly {SATURATION_RECEIPT_BYTES} bytes, got {}",
                bytes.len()
            ),
        ));
    }
    let body = &bytes[..SAT_BODY_LEN];
    let claimed_sha = read_sha256(bytes, SAT_BODY_LEN)?;
    let actual_sha = sha256_bytes(body);
    if !constant_time_eq_32(&claimed_sha, &actual_sha) {
        return Err(SignetReceiptError::new(
            "digest-mismatch",
            "SGNTSAT trailing SHA-256 digest mismatch",
        ));
    }
    if body[121..128].iter().any(|&b| b != 0) {
        return Err(SignetReceiptError::new(
            "nonzero-reserved",
            "SGNTSAT reserved trailer bytes must be zero",
        ));
    }
    validate_saturation_fields(
        read_u32_le(body, 8)?,
        read_u32_le(body, 12)?,
        read_sha256(body, 16)?,
        read_u32_le(body, 48)?,
        read_u32_le(body, 52)?,
        read_u64_le(body, 56)?,
        read_u64_le(body, 64)?,
        read_u64_le(body, 72)?,
        read_u64_le(body, 80)?,
        read_u64_le(body, 88)?,
        read_u64_le(body, 96)?,
        read_u64_le(body, 104)?,
        read_u64_le(body, 112)?,
        body[120],
        claimed_sha,
        "binary_sgntsat",
    )
}

struct ParsedVote {
    teacher_id_sha256: [u8; 32],
    model_revision_sha256: [u8; 32],
    score_bps: u16,
    verdict: u8,
}

#[allow(clippy::too_many_arguments)]
fn validate_council_fields(
    version: u32,
    flags: u32,
    prompt_corpus_sha256: [u8; 32],
    candidate_artifact_sha256: [u8; 32],
    min_quorum: u16,
    approval_threshold_bps: u16,
    final_verdict: u8,
    timestamp_ns: u64,
    votes: &[ParsedVote],
    receipt_sha256: [u8; 32],
    format: &str,
) -> Result<SignetReceiptSummary, SignetReceiptError> {
    if version != 1 {
        return Err(SignetReceiptError::new(
            "unsupported-version",
            format!("unsupported council receipt version {version}"),
        ));
    }
    if flags != 0 {
        return Err(SignetReceiptError::new(
            "nonzero-flags",
            "council receipt flags must be zero",
        ));
    }
    if prompt_corpus_sha256 == [0u8; 32]
        || candidate_artifact_sha256 == [0u8; 32]
        || timestamp_ns == 0
        || min_quorum == 0
        || approval_threshold_bps == 0
        || approval_threshold_bps > 10_000
    {
        return Err(SignetReceiptError::new(
            "invalid-receipt",
            "council receipt contains zero provenance hash, timestamp, or invalid quorum bounds",
        ));
    }
    let mut prev_teacher: Option<[u8; 32]> = None;
    let mut approved_votes: u32 = 0;
    let mut rejected_votes: u32 = 0;
    let mut abstain_votes: u32 = 0;
    for vote in votes {
        if vote.teacher_id_sha256 == [0u8; 32] || vote.model_revision_sha256 == [0u8; 32] {
            return Err(SignetReceiptError::new(
                "invalid-vote",
                "council vote has zero teacher or model revision digest",
            ));
        }
        if vote.score_bps > 10_000 {
            return Err(SignetReceiptError::new(
                "out-of-bounds",
                "council vote score_bps exceeds 10,000",
            ));
        }
        if let Some(prev) = prev_teacher
            && vote.teacher_id_sha256 <= prev
        {
            return Err(SignetReceiptError::new(
                "unsorted-votes",
                "council votes must be strictly sorted by teacher_id_sha256 without duplicates",
            ));
        }
        prev_teacher = Some(vote.teacher_id_sha256);
        match vote.verdict {
            0 => approved_votes += 1,
            1 => rejected_votes += 1,
            2 => abstain_votes += 1,
            _ => return Err(council_verdict_str(vote.verdict).unwrap_err()),
        }
    }
    let decisive = u64::from(approved_votes) + u64::from(rejected_votes);
    let expected = if decisive < u64::from(min_quorum) {
        2
    } else if u64::from(approved_votes) * 10_000 >= decisive * u64::from(approval_threshold_bps) {
        0
    } else {
        1
    };
    if final_verdict != expected {
        return Err(SignetReceiptError::new(
            "verdict-mismatch",
            "council final_verdict disagrees with deterministic quorum consensus",
        ));
    }
    let verdict = council_verdict_str(final_verdict)?;
    Ok(SignetReceiptSummary {
        format: format.to_owned(),
        kind: "teacher_council".into(),
        verified: true,
        version,
        receipt_sha256: hex_lower(&receipt_sha256),
        artifact_sha256: hex_lower(&candidate_artifact_sha256),
        prompt_corpus_sha256: Some(hex_lower(&prompt_corpus_sha256)),
        verdict: verdict.into(),
        healthy: final_verdict == 0,
        timestamp_ns: Some(timestamp_ns),
        gpu_profile_id: None,
        window_secs: None,
        achieved_tflops: None,
        hbm_bw_gbps: None,
        compute_util_bps: None,
        hbm_util_bps: None,
        active_vram_bytes: None,
        total_vram_bytes: None,
        energy_microjoules: None,
        energy_joules: None,
        tokens_processed: None,
        vote_count: Some(votes.len() as u32),
        approved_votes: Some(approved_votes),
        rejected_votes: Some(rejected_votes),
        abstain_votes: Some(abstain_votes),
        min_quorum: Some(min_quorum),
        approval_threshold_bps: Some(approval_threshold_bps),
    })
}

fn decode_binary_council(bytes: &[u8]) -> Result<SignetReceiptSummary, SignetReceiptError> {
    if bytes.len() < COUN_HEADER_LEN + TRAILER_LEN {
        return Err(SignetReceiptError::new(
            "truncated",
            "SGNTCOUN frame shorter than minimum header + trailer length",
        ));
    }
    let body_len = bytes.len() - TRAILER_LEN;
    let body = &bytes[..body_len];
    let claimed_sha = read_sha256(bytes, body_len)?;
    let actual_sha = sha256_bytes(body);
    if !constant_time_eq_32(&claimed_sha, &actual_sha) {
        return Err(SignetReceiptError::new(
            "digest-mismatch",
            "SGNTCOUN trailing SHA-256 digest mismatch",
        ));
    }
    if body[85..88] != [0, 0, 0] || body[100..104] != [0, 0, 0, 0] {
        return Err(SignetReceiptError::new(
            "nonzero-reserved",
            "SGNTCOUN reserved header bytes must be zero",
        ));
    }
    let version = read_u32_le(body, 8)?;
    let flags = read_u32_le(body, 12)?;
    let prompt_corpus_sha256 = read_sha256(body, 16)?;
    let candidate_artifact_sha256 = read_sha256(body, 48)?;
    let min_quorum = read_u16_le(body, 80)?;
    let approval_threshold_bps = read_u16_le(body, 82)?;
    let final_verdict = body[84];
    let timestamp_ns = read_u64_le(body, 88)?;
    let vote_count = read_u32_le(body, 96)? as usize;

    let expected_body_len = COUN_HEADER_LEN
        .checked_add(
            vote_count
                .checked_mul(COUN_VOTE_LEN)
                .ok_or_else(|| SignetReceiptError::new("overflow", "vote count overflow"))?,
        )
        .ok_or_else(|| SignetReceiptError::new("overflow", "body length overflow"))?;
    if body.len() != expected_body_len {
        return Err(SignetReceiptError::new(
            "count-mismatch",
            format!(
                "SGNTCOUN body length {} does not match {vote_count} votes",
                body.len()
            ),
        ));
    }
    let mut votes = Vec::with_capacity(vote_count);
    for idx in 0..vote_count {
        let off = COUN_HEADER_LEN + idx * COUN_VOTE_LEN;
        if body[off + 67..off + 72] != [0, 0, 0, 0, 0] {
            return Err(SignetReceiptError::new(
                "nonzero-reserved",
                "SGNTCOUN vote reserved bytes must be zero",
            ));
        }
        votes.push(ParsedVote {
            teacher_id_sha256: read_sha256(body, off)?,
            model_revision_sha256: read_sha256(body, off + 32)?,
            score_bps: read_u16_le(body, off + 64)?,
            verdict: body[off + 66],
        });
    }
    validate_council_fields(
        version,
        flags,
        prompt_corpus_sha256,
        candidate_artifact_sha256,
        min_quorum,
        approval_threshold_bps,
        final_verdict,
        timestamp_ns,
        &votes,
        claimed_sha,
        "binary_sgntcoun",
    )
}

fn parse_verdict_sat(val: &serde_json::Value) -> Result<u8, SignetReceiptError> {
    if let Some(s) = val.as_str() {
        match s.trim().to_ascii_lowercase().as_str() {
            "saturated" => Ok(0),
            "underutilized" => Ok(1),
            "aborted" => Ok(2),
            other => Err(SignetReceiptError::new(
                "invalid-verdict",
                format!("unknown saturation verdict '{other}'"),
            )),
        }
    } else if let Some(n) = val.as_u64() {
        u8::try_from(n)
            .map_err(|_| SignetReceiptError::new("invalid-verdict", "verdict out of range"))
    } else {
        Err(SignetReceiptError::new(
            "missing-field",
            "missing saturation verdict",
        ))
    }
}

fn parse_verdict_council(val: &serde_json::Value) -> Result<u8, SignetReceiptError> {
    if let Some(s) = val.as_str() {
        match s.trim().to_ascii_lowercase().as_str() {
            "approved" => Ok(0),
            "rejected" => Ok(1),
            "abstain" => Ok(2),
            other => Err(SignetReceiptError::new(
                "invalid-verdict",
                format!("unknown council verdict '{other}'"),
            )),
        }
    } else if let Some(n) = val.as_u64() {
        u8::try_from(n)
            .map_err(|_| SignetReceiptError::new("invalid-verdict", "verdict out of range"))
    } else {
        Err(SignetReceiptError::new(
            "missing-field",
            "missing council verdict",
        ))
    }
}

fn req_u64(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<u64, SignetReceiptError> {
    obj.get(key)
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| {
            SignetReceiptError::new("missing-field", format!("missing u64 field '{key}'"))
        })
}

fn req_sha256(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<[u8; 32], SignetReceiptError> {
    let raw = obj
        .get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            SignetReceiptError::new("missing-field", format!("missing hex digest field '{key}'"))
        })?;
    decode_hex_32(raw)
}

fn decode_json_receipt(bytes: &[u8]) -> Result<SignetReceiptSummary, SignetReceiptError> {
    let root: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| {
        SignetReceiptError::new("invalid-json", format!("invalid receipt JSON: {e}"))
    })?;
    let mut obj = root
        .as_object()
        .ok_or_else(|| SignetReceiptError::new("invalid-json", "receipt JSON must be an object"))?;
    if let Some(inner) = obj.get("data").and_then(serde_json::Value::as_object) {
        obj = inner;
    } else if let Some(inner) = obj.get("payload").and_then(serde_json::Value::as_object) {
        obj = inner;
    } else if let Some(inner) = obj.get("receipt").and_then(serde_json::Value::as_object) {
        obj = inner;
    }

    if let Some(hex) = obj
        .get("frame_hex")
        .or_else(|| obj.get("wire_hex"))
        .and_then(serde_json::Value::as_str)
    {
        let raw = decode_hex_bytes(hex)?;
        return decode_signet_receipt(&raw);
    }

    let kind_hint = obj
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .map(str::to_ascii_lowercase);

    // Accept pre-verified summary JSON emitted directly by `signet receipt verify --format json`.
    if obj.get("ok").and_then(serde_json::Value::as_bool) == Some(true)
        && obj.get("verified").and_then(serde_json::Value::as_bool) == Some(true)
        && let Some(receipt_hex) = obj
            .get("receipt_sha256")
            .and_then(serde_json::Value::as_str)
    {
        let receipt_sha = decode_hex_32(receipt_hex)?;
        if receipt_sha == [0u8; 32] {
            return Err(SignetReceiptError::new(
                "invalid-receipt",
                "signet summary receipt_sha256 must be non-zero",
            ));
        }
        if matches!(
            kind_hint.as_deref(),
            Some("foundrysaturation" | "foundry_saturation")
        ) && !obj.contains_key("peak_gflops")
        {
            let verdict_code = parse_verdict_sat(obj.get("verdict").ok_or_else(|| {
                SignetReceiptError::new("missing-field", "missing verdict field")
            })?)?;
            let verdict = saturation_verdict_str(verdict_code)?;
            let energy_uj = obj
                .get("energy_microjoules")
                .and_then(serde_json::Value::as_u64);
            let energy_joules =
                energy_uj.map(|uj| EnergyMicroJoules::from_microjoules(uj).as_joules_f64());
            let artifact_hex = obj
                .get("workload_sha256")
                .or_else(|| obj.get("artifact_sha256"))
                .and_then(serde_json::Value::as_str)
                .map(decode_hex_32)
                .transpose()?
                .map(|b| hex_lower(&b))
                .unwrap_or_else(|| hex_lower(&receipt_sha));
            return Ok(SignetReceiptSummary {
                format: "json_signet_cli_saturation".into(),
                kind: "foundry_saturation".into(),
                verified: true,
                version: 1,
                receipt_sha256: hex_lower(&receipt_sha),
                artifact_sha256: artifact_hex,
                prompt_corpus_sha256: None,
                verdict: verdict.into(),
                healthy: verdict_code == 0,
                timestamp_ns: None,
                gpu_profile_id: obj
                    .get("gpu_profile_id")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok()),
                window_secs: obj
                    .get("window_secs")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok()),
                achieved_tflops: obj
                    .get("achieved_tflops")
                    .and_then(serde_json::Value::as_f64),
                hbm_bw_gbps: obj.get("hbm_bw_gbps").and_then(serde_json::Value::as_f64),
                compute_util_bps: obj
                    .get("compute_util_bps")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok()),
                hbm_util_bps: obj
                    .get("hbm_util_bps")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok()),
                active_vram_bytes: obj
                    .get("active_vram_bytes")
                    .and_then(serde_json::Value::as_u64),
                total_vram_bytes: obj
                    .get("total_vram_bytes")
                    .and_then(serde_json::Value::as_u64),
                energy_microjoules: energy_uj,
                energy_joules,
                tokens_processed: obj
                    .get("tokens_processed")
                    .and_then(serde_json::Value::as_u64),
                vote_count: None,
                approved_votes: None,
                rejected_votes: None,
                abstain_votes: None,
                min_quorum: None,
                approval_threshold_bps: None,
            });
        }
        if matches!(
            kind_hint.as_deref(),
            Some("teachercouncil" | "teacher_council")
        ) && !obj.contains_key("votes")
        {
            let verdict_val = obj
                .get("final_verdict")
                .or_else(|| obj.get("verdict"))
                .ok_or_else(|| {
                    SignetReceiptError::new("missing-field", "missing final_verdict field")
                })?;
            let verdict_code = parse_verdict_council(verdict_val)?;
            let verdict = council_verdict_str(verdict_code)?;
            let artifact_hex = obj
                .get("candidate_artifact_sha256")
                .or_else(|| obj.get("artifact_sha256"))
                .and_then(serde_json::Value::as_str)
                .map(decode_hex_32)
                .transpose()?
                .map(|b| hex_lower(&b))
                .unwrap_or_else(|| hex_lower(&receipt_sha));
            return Ok(SignetReceiptSummary {
                format: "json_signet_cli_council".into(),
                kind: "teacher_council".into(),
                verified: true,
                version: 1,
                receipt_sha256: hex_lower(&receipt_sha),
                artifact_sha256: artifact_hex,
                prompt_corpus_sha256: obj
                    .get("prompt_corpus_sha256")
                    .and_then(serde_json::Value::as_str)
                    .map(decode_hex_32)
                    .transpose()?
                    .map(|b| hex_lower(&b)),
                verdict: verdict.into(),
                healthy: verdict_code == 0,
                timestamp_ns: obj.get("timestamp_ns").and_then(serde_json::Value::as_u64),
                gpu_profile_id: None,
                window_secs: None,
                achieved_tflops: None,
                hbm_bw_gbps: None,
                compute_util_bps: None,
                hbm_util_bps: None,
                active_vram_bytes: None,
                total_vram_bytes: None,
                energy_microjoules: None,
                energy_joules: None,
                tokens_processed: None,
                vote_count: obj
                    .get("vote_count")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok()),
                approved_votes: None,
                rejected_votes: None,
                abstain_votes: None,
                min_quorum: obj
                    .get("min_quorum")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok()),
                approval_threshold_bps: obj
                    .get("approval_threshold_bps")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok()),
            });
        }
    }

    let is_council =
        matches!(
            kind_hint.as_deref(),
            Some("teacher_council" | "teachercouncil" | "council")
        ) || (kind_hint.is_none() && obj.contains_key("votes") && obj.contains_key("min_quorum"));
    let is_saturation = matches!(
        kind_hint.as_deref(),
        Some("foundry_saturation" | "foundrysaturation" | "saturation")
    ) || (kind_hint.is_none()
        && obj.contains_key("achieved_gflops")
        && obj.contains_key("peak_gflops"));

    if is_saturation {
        let version = obj
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(1) as u32;
        let flags = obj
            .get("flags")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32;
        let workload_sha256 = req_sha256(obj, "workload_sha256")?;
        let gpu_profile_id = u32::try_from(req_u64(obj, "gpu_profile_id")?).map_err(|_| {
            SignetReceiptError::new("out-of-bounds", "gpu_profile_id overflows u32")
        })?;
        let window_secs = u32::try_from(req_u64(obj, "window_secs")?)
            .map_err(|_| SignetReceiptError::new("out-of-bounds", "window_secs overflows u32"))?;
        let achieved_gflops = req_u64(obj, "achieved_gflops")?;
        let peak_gflops = req_u64(obj, "peak_gflops")?;
        let achieved_hbm_mb_s = req_u64(obj, "achieved_hbm_mb_s")?;
        let peak_hbm_mb_s = req_u64(obj, "peak_hbm_mb_s")?;
        let active_vram_bytes = req_u64(obj, "active_vram_bytes")?;
        let total_vram_bytes = req_u64(obj, "total_vram_bytes")?;
        let energy_uj = obj
            .get("energy_microjoules")
            .or_else(|| obj.get("energy_uj"))
            .or_else(|| obj.get("energy"))
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                SignetReceiptError::new("missing-field", "missing energy_microjoules field")
            })?;
        let tokens_processed = req_u64(obj, "tokens_processed")?;
        let verdict_val = obj
            .get("verdict")
            .ok_or_else(|| SignetReceiptError::new("missing-field", "missing verdict field"))?;
        let verdict_code = parse_verdict_sat(verdict_val)?;

        let mut body = [0u8; SAT_BODY_LEN];
        body[0..8].copy_from_slice(SATURATION_RECEIPT_MAGIC);
        body[8..12].copy_from_slice(&version.to_le_bytes());
        body[12..16].copy_from_slice(&flags.to_le_bytes());
        body[16..48].copy_from_slice(&workload_sha256);
        body[48..52].copy_from_slice(&gpu_profile_id.to_le_bytes());
        body[52..56].copy_from_slice(&window_secs.to_le_bytes());
        body[56..64].copy_from_slice(&achieved_gflops.to_le_bytes());
        body[64..72].copy_from_slice(&peak_gflops.to_le_bytes());
        body[72..80].copy_from_slice(&achieved_hbm_mb_s.to_le_bytes());
        body[80..88].copy_from_slice(&peak_hbm_mb_s.to_le_bytes());
        body[88..96].copy_from_slice(&active_vram_bytes.to_le_bytes());
        body[96..104].copy_from_slice(&total_vram_bytes.to_le_bytes());
        body[104..112].copy_from_slice(&energy_uj.to_le_bytes());
        body[112..120].copy_from_slice(&tokens_processed.to_le_bytes());
        body[120] = verdict_code;
        let computed_sha = sha256_bytes(&body);
        if let Some(claimed_hex) = obj
            .get("receipt_sha256")
            .and_then(serde_json::Value::as_str)
        {
            let claimed = decode_hex_32(claimed_hex)?;
            if !constant_time_eq_32(&claimed, &computed_sha) {
                return Err(SignetReceiptError::new(
                    "digest-mismatch",
                    "JSON saturation receipt_sha256 digest mismatch",
                ));
            }
        }
        return validate_saturation_fields(
            version,
            flags,
            workload_sha256,
            gpu_profile_id,
            window_secs,
            achieved_gflops,
            peak_gflops,
            achieved_hbm_mb_s,
            peak_hbm_mb_s,
            active_vram_bytes,
            total_vram_bytes,
            energy_uj,
            tokens_processed,
            verdict_code,
            computed_sha,
            "json_foundry_saturation",
        );
    }

    if is_council {
        let version = obj
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(1) as u32;
        let flags = obj
            .get("flags")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32;
        let prompt_corpus_sha256 = req_sha256(obj, "prompt_corpus_sha256")?;
        let candidate_artifact_sha256 = req_sha256(obj, "candidate_artifact_sha256")?;
        let min_quorum = u16::try_from(req_u64(obj, "min_quorum")?)
            .map_err(|_| SignetReceiptError::new("out-of-bounds", "min_quorum overflows u16"))?;
        let approval_threshold_bps = u16::try_from(req_u64(obj, "approval_threshold_bps")?)
            .map_err(|_| {
                SignetReceiptError::new("out-of-bounds", "approval_threshold_bps overflows u16")
            })?;
        let timestamp_ns = req_u64(obj, "timestamp_ns")?;
        let verdict_val = obj
            .get("final_verdict")
            .or_else(|| obj.get("verdict"))
            .ok_or_else(|| {
                SignetReceiptError::new("missing-field", "missing final_verdict field")
            })?;
        let final_verdict = parse_verdict_council(verdict_val)?;
        let raw_votes = obj
            .get("votes")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| SignetReceiptError::new("missing-field", "missing votes array"))?;
        let mut votes = Vec::with_capacity(raw_votes.len());
        for raw_vote in raw_votes {
            let vobj = raw_vote.as_object().ok_or_else(|| {
                SignetReceiptError::new("invalid-vote", "vote entry must be a JSON object")
            })?;
            let score_bps = u16::try_from(req_u64(vobj, "score_bps")?)
                .map_err(|_| SignetReceiptError::new("out-of-bounds", "score_bps overflows u16"))?;
            let verdict = parse_verdict_council(vobj.get("verdict").ok_or_else(|| {
                SignetReceiptError::new("missing-field", "vote missing verdict")
            })?)?;
            votes.push(ParsedVote {
                teacher_id_sha256: req_sha256(vobj, "teacher_id_sha256")?,
                model_revision_sha256: req_sha256(vobj, "model_revision_sha256")?,
                score_bps,
                verdict,
            });
        }
        let vote_count = u32::try_from(votes.len())
            .map_err(|_| SignetReceiptError::new("overflow", "vote count overflows u32"))?;
        let mut body = Vec::with_capacity(COUN_HEADER_LEN + votes.len() * COUN_VOTE_LEN);
        body.extend_from_slice(COUNCIL_RECEIPT_MAGIC);
        body.extend_from_slice(&version.to_le_bytes());
        body.extend_from_slice(&flags.to_le_bytes());
        body.extend_from_slice(&prompt_corpus_sha256);
        body.extend_from_slice(&candidate_artifact_sha256);
        body.extend_from_slice(&min_quorum.to_le_bytes());
        body.extend_from_slice(&approval_threshold_bps.to_le_bytes());
        body.push(final_verdict);
        body.extend_from_slice(&[0u8; 3]);
        body.extend_from_slice(&timestamp_ns.to_le_bytes());
        body.extend_from_slice(&vote_count.to_le_bytes());
        body.extend_from_slice(&[0u8; 4]);
        for vote in &votes {
            body.extend_from_slice(&vote.teacher_id_sha256);
            body.extend_from_slice(&vote.model_revision_sha256);
            body.extend_from_slice(&vote.score_bps.to_le_bytes());
            body.push(vote.verdict);
            body.extend_from_slice(&[0u8; 5]);
        }
        let computed_sha = sha256_bytes(&body);
        if let Some(claimed_hex) = obj
            .get("receipt_sha256")
            .and_then(serde_json::Value::as_str)
        {
            let claimed = decode_hex_32(claimed_hex)?;
            if !constant_time_eq_32(&claimed, &computed_sha) {
                return Err(SignetReceiptError::new(
                    "digest-mismatch",
                    "JSON council receipt_sha256 digest mismatch",
                ));
            }
        }
        return validate_council_fields(
            version,
            flags,
            prompt_corpus_sha256,
            candidate_artifact_sha256,
            min_quorum,
            approval_threshold_bps,
            final_verdict,
            timestamp_ns,
            &votes,
            computed_sha,
            "json_teacher_council",
        );
    }

    Err(SignetReceiptError::new(
        "unknown-json-receipt",
        "JSON object is neither a Signet foundry_saturation nor teacher_council receipt",
    ))
}
