//! Sans-I/O Non-Von-Neumann 4-rung ablation ingestion and pairwise hardware
//! interference matrix analyzer.
//!
//! All arithmetic runs in deterministic checked integer micro-units and basis
//! points over ordered `BTreeMap` / `BTreeSet` collections with zero ambient
//! I/O, zero `HashMap`/`HashSet` iteration, and zero vendor identifiers.

use fabric_evidence::sha256_bytes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

/// Maximum valid rung index in the 4-rung ablation ladder (`0..=3`).
pub const MAX_ABLATION_RUNG_ID: u8 = 3;
/// Maximum valid basis-point fraction (`100.00% = 10,000 bps`).
pub const MAX_OVERLAP_BPS: u32 = 10_000;
/// Maximum valid additive deadband in basis points (`100.00% = 10,000 bps`).
pub const MAX_ADDITIVE_BAND_BPS: u32 = 10_000;
/// Fixed-point integer scale for continuous telemetry rates (`1.0 = 1,000,000`).
pub const MICRO_UNITS_SCALE: u64 = 1_000_000;
/// Maximum accepted JSON payload size for bounded offline ingestion (`1 MiB`).
pub const MAX_ABLATION_INPUT_BYTES: usize = 1_048_576;
/// Maximum records allowed in a single bounded ablation batch.
pub const MAX_ABLATION_BATCH_RECORDS: usize = 256;
/// Upper bound on any single integer metric magnitude (`i64::MAX / 4`), ensuring
/// any 4-term linear combination `M_AB - M_A - M_B + M_0` fits safely in `i64`.
pub const MAX_ABLATION_METRIC_MAGNITUDE: u64 = (i64::MAX as u64) / 4;

/// Coined sovereign Post-Von-Neumann design patterns tracked across 4-rung ablations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PostVonNeumannPattern {
    /// Stigmergic Doorbell Dataflow.
    Sdd,
    /// Laminar SRAM Flow.
    Lsf,
    /// Register-Circuit Lookup.
    Rcl,
    /// Harvard Weight Weaving.
    Hww,
    /// Commit-On-Warrant Speculation.
    Cows,
    /// Lookahead Associative Rescue.
    Lar,
}

impl PostVonNeumannPattern {
    /// All six patterns in deterministic canonical order (`O(1)`).
    pub const ALL: [Self; 6] = [
        Self::Sdd,
        Self::Lsf,
        Self::Rcl,
        Self::Hww,
        Self::Cows,
        Self::Lar,
    ];

    /// Canonical uppercase pattern code (`O(1)`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Sdd => "SDD",
            Self::Lsf => "LSF",
            Self::Rcl => "RCL",
            Self::Hww => "HWW",
            Self::Cows => "COWS",
            Self::Lar => "LAR",
        }
    }
}

impl fmt::Display for PostVonNeumannPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for PostVonNeumannPattern {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "SDD" => Ok(Self::Sdd),
            "LSF" => Ok(Self::Lsf),
            "RCL" => Ok(Self::Rcl),
            "HWW" => Ok(Self::Hww),
            "COWS" => Ok(Self::Cows),
            "LAR" => Ok(Self::Lar),
            _ => Err("unknown Post-Von-Neumann pattern code"),
        }
    }
}

/// Direction of improvement for an observed hardware telemetry metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricPolarity {
    HigherIsBetter,
    LowerIsBetter,
}

/// Deterministic classification of the pairwise interaction term
/// `Delta_AB = M_AB - M_A - M_B + M_0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterferenceClass {
    Constructive,
    Destructive,
    Additive,
}

/// Hardware and throughput metrics evaluated in the pairwise interference matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterferenceMetric {
    EffectiveTokS,
    RawTokS,
    MjPerVerifiedTask,
    LlcLoadMisses,
    L1IcacheLoadMisses,
    CuLaunchCount,
    IoUringOverlapBps,
    TreewyZeroCopyRollbacks,
}

impl InterferenceMetric {
    /// All eight tracked hardware metrics in deterministic canonical order (`O(1)`).
    pub const ALL: [Self; 8] = [
        Self::EffectiveTokS,
        Self::RawTokS,
        Self::MjPerVerifiedTask,
        Self::LlcLoadMisses,
        Self::L1IcacheLoadMisses,
        Self::CuLaunchCount,
        Self::IoUringOverlapBps,
        Self::TreewyZeroCopyRollbacks,
    ];

    /// Returns whether higher or lower values represent hardware improvement (`O(1)`).
    #[must_use]
    pub const fn polarity(self) -> MetricPolarity {
        match self {
            Self::EffectiveTokS | Self::RawTokS | Self::IoUringOverlapBps => {
                MetricPolarity::HigherIsBetter
            }
            Self::MjPerVerifiedTask
            | Self::LlcLoadMisses
            | Self::L1IcacheLoadMisses
            | Self::CuLaunchCount
            | Self::TreewyZeroCopyRollbacks => MetricPolarity::LowerIsBetter,
        }
    }

    /// Returns the exact integer storage unit for this metric (`O(1)`).
    #[must_use]
    pub const fn unit(self) -> &'static str {
        match self {
            Self::EffectiveTokS | Self::RawTokS => "micro_tok_s",
            Self::MjPerVerifiedTask => "micro_mj",
            Self::IoUringOverlapBps => "bps",
            Self::LlcLoadMisses
            | Self::L1IcacheLoadMisses
            | Self::CuLaunchCount
            | Self::TreewyZeroCopyRollbacks => "count",
        }
    }

    /// Returns the canonical snake_case metric name (`O(1)`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::EffectiveTokS => "effective_tok_s",
            Self::RawTokS => "raw_tok_s",
            Self::MjPerVerifiedTask => "mj_per_verified_task",
            Self::LlcLoadMisses => "llc_load_misses",
            Self::L1IcacheLoadMisses => "l1_icache_load_misses",
            Self::CuLaunchCount => "cu_launch_count",
            Self::IoUringOverlapBps => "io_uring_overlap_bps",
            Self::TreewyZeroCopyRollbacks => "treewy_zero_copy_rollbacks",
        }
    }
}

/// Fail-closed error returned by ablation ingestion and interference analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AblationError {
    /// Lexical/structural JSON or framing rejection (maps to CLI exit code `2`).
    InvalidJson { code: &'static str, message: String },
    /// Domain bound or structural invariant rejection (maps to CLI exit code `3`).
    DomainBound { code: &'static str, message: String },
    /// Checked integer arithmetic overflow on hostile counts/rates (maps to CLI exit code `3`).
    ArithmeticOverflow { code: &'static str, message: String },
}

impl AblationError {
    fn invalid_json(code: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidJson {
            code,
            message: message.into(),
        }
    }

    fn domain(code: &'static str, message: impl Into<String>) -> Self {
        Self::DomainBound {
            code,
            message: message.into(),
        }
    }

    fn overflow(message: impl Into<String>) -> Self {
        Self::ArithmeticOverflow {
            code: "arithmetic_overflow",
            message: message.into(),
        }
    }

    /// Returns the stable machine-readable error code (`O(1)`).
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidJson { code, .. }
            | Self::DomainBound { code, .. }
            | Self::ArithmeticOverflow { code, .. } => code,
        }
    }

    /// Returns the human-readable failure detail (`O(1)`).
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidJson { message, .. }
            | Self::DomainBound { message, .. }
            | Self::ArithmeticOverflow { message, .. } => message,
        }
    }

    /// Returns `true` when this error reflects malformed/unknown-field JSON syntax (`O(1)`).
    #[must_use]
    pub const fn is_json_syntax_error(&self) -> bool {
        matches!(self, Self::InvalidJson { .. })
    }
}

impl fmt::Display for AblationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code(), self.message())
    }
}

impl std::error::Error for AblationError {}

/// Raw structured 4-rung ablation observation record (fail-closed unknown-field rejection).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AblationRecord {
    pub rung_id: u8,
    pub active_patterns: Vec<PostVonNeumannPattern>,
    pub llc_load_misses: u64,
    pub l1_icache_load_misses: u64,
    pub cu_launch_count: u64,
    pub io_uring_overlap_bps: u32,
    pub treewy_zero_copy_rollbacks: u64,
    pub raw_tok_s: f64,
    pub effective_tok_s: f64,
    pub mj_per_verified_task: f64,
}

/// Optional JSON envelope for `fabric analyze-interference` supporting an explicit
/// `additive_band_bps` deadband (fail-closed unknown-field rejection).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterferenceAnalysisRequest {
    pub records: Vec<AblationRecord>,
    #[serde(default)]
    pub additive_band_bps: u32,
}

/// Validated, canonically ordered ablation record in exact integer micro-units and basis points.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedAblationRecord {
    pub rung_id: u8,
    pub active_patterns: Vec<PostVonNeumannPattern>,
    pub llc_load_misses: u64,
    pub l1_icache_load_misses: u64,
    pub cu_launch_count: u64,
    pub io_uring_overlap_bps: u32,
    pub treewy_zero_copy_rollbacks: u64,
    pub raw_tok_s_micro: u64,
    pub effective_tok_s_micro: u64,
    pub mj_per_verified_task_micro: u64,
    pub verification_yield_bps: u32,
    pub record_sha256: String,
}

impl NormalizedAblationRecord {
    fn metric_value(&self, metric: InterferenceMetric) -> Result<i64, AblationError> {
        let raw = match metric {
            InterferenceMetric::EffectiveTokS => self.effective_tok_s_micro,
            InterferenceMetric::RawTokS => self.raw_tok_s_micro,
            InterferenceMetric::MjPerVerifiedTask => self.mj_per_verified_task_micro,
            InterferenceMetric::LlcLoadMisses => self.llc_load_misses,
            InterferenceMetric::L1IcacheLoadMisses => self.l1_icache_load_misses,
            InterferenceMetric::CuLaunchCount => self.cu_launch_count,
            InterferenceMetric::IoUringOverlapBps => u64::from(self.io_uring_overlap_bps),
            InterferenceMetric::TreewyZeroCopyRollbacks => self.treewy_zero_copy_rollbacks,
        };
        i64::try_from(raw).map_err(|_| {
            AblationError::overflow(format!("metric `{}` overflows i64", metric.name()))
        })
    }
}

/// Pairwise interaction outcome for one hardware metric (`Delta_AB = M_AB - M_A - M_B + M_0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricInterference {
    pub metric: InterferenceMetric,
    pub polarity: MetricPolarity,
    pub unit: String,
    pub baseline: i64,
    pub solo_a: i64,
    pub solo_b: i64,
    pub combined: i64,
    pub delta: i64,
    pub delta_bps: Option<i64>,
    pub classification: InterferenceClass,
}

/// Complete pairwise interference assessment for an ordered pattern pair `(pattern_a, pattern_b)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairwiseInterferenceEntry {
    pub pattern_a: PostVonNeumannPattern,
    pub pattern_b: PostVonNeumannPattern,
    pub overall_classification: InterferenceClass,
    pub primary_throughput_class: InterferenceClass,
    pub primary_energy_class: InterferenceClass,
    pub constructive_metrics: usize,
    pub destructive_metrics: usize,
    pub additive_metrics: usize,
    pub metrics: Vec<MetricInterference>,
}

/// Deterministic pairwise hardware interference matrix across a 4-rung ablation suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterferenceMatrix {
    pub additive_band_bps: u32,
    pub baseline_rung_id: u8,
    pub total_records: usize,
    pub solo_record_count: usize,
    pub pairwise_record_count: usize,
    pub higher_order_record_count: usize,
    pub constructive_pairs: usize,
    pub destructive_pairs: usize,
    pub additive_pairs: usize,
    pub pairs: Vec<PairwiseInterferenceEntry>,
    pub matrix_sha256: String,
}

fn check_counter_bound(field: &str, value: u64) -> Result<u64, AblationError> {
    if value > MAX_ABLATION_METRIC_MAGNITUDE {
        return Err(AblationError::overflow(format!(
            "{field} value {value} exceeds checked arithmetic ceiling {MAX_ABLATION_METRIC_MAGNITUDE}"
        )));
    }
    Ok(value)
}

fn f64_to_micro_units(field: &str, value: f64) -> Result<u64, AblationError> {
    if !value.is_finite() {
        return Err(AblationError::domain(
            "non_finite_metric",
            format!("{field} must be finite"),
        ));
    }
    if value.is_sign_negative() {
        return Err(AblationError::domain(
            "negative_metric",
            format!("{field} must be non-negative (got {value})"),
        ));
    }
    let scaled = value * (MICRO_UNITS_SCALE as f64);
    let ceiling = MAX_ABLATION_METRIC_MAGNITUDE as f64;
    if !scaled.is_finite() || scaled > ceiling {
        return Err(AblationError::overflow(format!(
            "{field} scaled to micro-units exceeds checked arithmetic ceiling"
        )));
    }
    let rounded = (scaled + 0.5) as u64;
    check_counter_bound(field, rounded)
}

fn hex_encode_32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hash_normalized_record(
    record: &AblationRecord,
    patterns: &[PostVonNeumannPattern],
    raw_tok_s_micro: u64,
    effective_tok_s_micro: u64,
    mj_per_verified_task_micro: u64,
) -> String {
    let mut buf = Vec::with_capacity(128);
    buf.extend_from_slice(b"FABRIC_ABLATION_V1\0");
    buf.push(record.rung_id);
    buf.push(patterns.len() as u8);
    for p in patterns {
        buf.extend_from_slice(p.code().as_bytes());
        buf.push(0);
    }
    buf.extend_from_slice(&record.llc_load_misses.to_le_bytes());
    buf.extend_from_slice(&record.l1_icache_load_misses.to_le_bytes());
    buf.extend_from_slice(&record.cu_launch_count.to_le_bytes());
    buf.extend_from_slice(&record.io_uring_overlap_bps.to_le_bytes());
    buf.extend_from_slice(&record.treewy_zero_copy_rollbacks.to_le_bytes());
    buf.extend_from_slice(&raw_tok_s_micro.to_le_bytes());
    buf.extend_from_slice(&effective_tok_s_micro.to_le_bytes());
    buf.extend_from_slice(&mj_per_verified_task_micro.to_le_bytes());
    hex_encode_32(&sha256_bytes(&buf))
}

fn hash_matrix(
    additive_band_bps: u32,
    baseline_rung_id: u8,
    pairs: &[PairwiseInterferenceEntry],
) -> String {
    let mut buf = Vec::with_capacity(64 + pairs.len() * 128);
    buf.extend_from_slice(b"FABRIC_INTERFERENCE_MATRIX_V1\0");
    buf.extend_from_slice(&additive_band_bps.to_le_bytes());
    buf.push(baseline_rung_id);
    buf.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for pair in pairs {
        buf.extend_from_slice(pair.pattern_a.code().as_bytes());
        buf.push(b',');
        buf.extend_from_slice(pair.pattern_b.code().as_bytes());
        buf.push(0);
        for m in &pair.metrics {
            buf.extend_from_slice(m.metric.name().as_bytes());
            buf.push(0);
            buf.extend_from_slice(&m.baseline.to_le_bytes());
            buf.extend_from_slice(&m.solo_a.to_le_bytes());
            buf.extend_from_slice(&m.solo_b.to_le_bytes());
            buf.extend_from_slice(&m.combined.to_le_bytes());
            buf.extend_from_slice(&m.delta.to_le_bytes());
            match m.delta_bps {
                Some(bps) => {
                    buf.push(1);
                    buf.extend_from_slice(&bps.to_le_bytes());
                }
                None => buf.push(0),
            }
            let cls = match m.classification {
                InterferenceClass::Constructive => 1u8,
                InterferenceClass::Destructive => 2u8,
                InterferenceClass::Additive => 0u8,
            };
            buf.push(cls);
        }
    }
    hex_encode_32(&sha256_bytes(&buf))
}

/// Validates and canonicalizes one [`AblationRecord`] into exact integer micro-units.
///
/// Complexity: `O(K log K)` time and `O(K)` space where `K <= 6` is `active_patterns.len()`.
pub fn validate_ablation_record(
    record: &AblationRecord,
) -> Result<NormalizedAblationRecord, AblationError> {
    if record.rung_id > MAX_ABLATION_RUNG_ID {
        return Err(AblationError::domain(
            "rung_id_out_of_bounds",
            format!(
                "rung_id {} exceeds 4-rung maximum {}",
                record.rung_id, MAX_ABLATION_RUNG_ID
            ),
        ));
    }
    if record.io_uring_overlap_bps > MAX_OVERLAP_BPS {
        return Err(AblationError::domain(
            "overlap_bps_out_of_bounds",
            format!(
                "io_uring_overlap_bps {} exceeds maximum {}",
                record.io_uring_overlap_bps, MAX_OVERLAP_BPS
            ),
        ));
    }

    let mut pattern_set = BTreeSet::new();
    for &pat in &record.active_patterns {
        if !pattern_set.insert(pat) {
            return Err(AblationError::domain(
                "duplicate_active_pattern",
                format!("duplicate pattern `{}` in active_patterns", pat.code()),
            ));
        }
    }
    let active_patterns: Vec<PostVonNeumannPattern> = pattern_set.into_iter().collect();
    if record.rung_id == 0 && !active_patterns.is_empty() {
        return Err(AblationError::domain(
            "rung_pattern_mismatch",
            "rung_id 0 (baseline) requires empty active_patterns []",
        ));
    }
    if record.rung_id > 0 && active_patterns.is_empty() {
        return Err(AblationError::domain(
            "rung_pattern_mismatch",
            format!(
                "rung_id {} requires at least one active pattern",
                record.rung_id
            ),
        ));
    }

    let llc_load_misses = check_counter_bound("llc_load_misses", record.llc_load_misses)?;
    let l1_icache_load_misses =
        check_counter_bound("l1_icache_load_misses", record.l1_icache_load_misses)?;
    let cu_launch_count = check_counter_bound("cu_launch_count", record.cu_launch_count)?;
    let treewy_zero_copy_rollbacks = check_counter_bound(
        "treewy_zero_copy_rollbacks",
        record.treewy_zero_copy_rollbacks,
    )?;

    let raw_tok_s_micro = f64_to_micro_units("raw_tok_s", record.raw_tok_s)?;
    let effective_tok_s_micro = f64_to_micro_units("effective_tok_s", record.effective_tok_s)?;
    let mj_per_verified_task_micro =
        f64_to_micro_units("mj_per_verified_task", record.mj_per_verified_task)?;

    if record.effective_tok_s > record.raw_tok_s || effective_tok_s_micro > raw_tok_s_micro {
        return Err(AblationError::domain(
            "effective_exceeds_raw",
            format!(
                "effective_tok_s ({}) cannot exceed raw_tok_s ({})",
                record.effective_tok_s, record.raw_tok_s
            ),
        ));
    }

    let verification_yield_bps = if raw_tok_s_micro == 0 {
        0
    } else {
        let num = u128::from(effective_tok_s_micro)
            .checked_mul(10_000)
            .and_then(|v| v.checked_add(u128::from(raw_tok_s_micro) / 2))
            .ok_or_else(|| AblationError::overflow("verification_yield_bps overflow"))?;
        let bps = num / u128::from(raw_tok_s_micro);
        u32::try_from(bps)
            .map_err(|_| AblationError::overflow("verification_yield_bps overflows u32"))?
    };

    let record_sha256 = hash_normalized_record(
        record,
        &active_patterns,
        raw_tok_s_micro,
        effective_tok_s_micro,
        mj_per_verified_task_micro,
    );

    Ok(NormalizedAblationRecord {
        rung_id: record.rung_id,
        active_patterns,
        llc_load_misses,
        l1_icache_load_misses,
        cu_launch_count,
        io_uring_overlap_bps: record.io_uring_overlap_bps,
        treewy_zero_copy_rollbacks,
        raw_tok_s_micro,
        effective_tok_s_micro,
        mj_per_verified_task_micro,
        verification_yield_bps,
        record_sha256,
    })
}

fn prepare_json_str(raw: &[u8]) -> Result<&str, AblationError> {
    if raw.len() > MAX_ABLATION_INPUT_BYTES {
        return Err(AblationError::invalid_json(
            "input_too_large",
            format!(
                "input length {} exceeds maximum {} bytes",
                raw.len(),
                MAX_ABLATION_INPUT_BYTES
            ),
        ));
    }
    let text = std::str::from_utf8(raw)
        .map_err(|e| AblationError::invalid_json("invalid_utf8", format!("invalid UTF-8: {e}")))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(AblationError::invalid_json(
            "empty_input",
            "empty JSON payload",
        ));
    }
    Ok(trimmed)
}

/// Strictly decodes and validates a single JSON [`AblationRecord`] (fail-closed).
///
/// Complexity: `O(N)` time and space in `raw.len()`.
pub fn decode_ablation_record_json(raw: &[u8]) -> Result<NormalizedAblationRecord, AblationError> {
    let trimmed = prepare_json_str(raw)?;
    let record: AblationRecord = serde_json::from_str(trimmed)
        .map_err(|e| AblationError::invalid_json("invalid_json", format!("malformed JSON: {e}")))?;
    validate_ablation_record(&record)
}

/// Strictly decodes and validates either a single JSON [`AblationRecord`] object or
/// a bounded JSON array of [`AblationRecord`] entries (fail-closed).
///
/// Complexity: `O(N)` time and space in `raw.len()`.
pub fn decode_ablation_batch_json(
    raw: &[u8],
) -> Result<Vec<NormalizedAblationRecord>, AblationError> {
    let trimmed = prepare_json_str(raw)?;
    if trimmed.starts_with('[') {
        let records: Vec<AblationRecord> = serde_json::from_str(trimmed).map_err(|e| {
            AblationError::invalid_json("invalid_json", format!("malformed JSON array: {e}"))
        })?;
        if records.is_empty() {
            return Err(AblationError::domain(
                "empty_batch",
                "ablation batch must contain at least one record",
            ));
        }
        if records.len() > MAX_ABLATION_BATCH_RECORDS {
            return Err(AblationError::domain(
                "batch_too_large",
                format!(
                    "ablation batch length {} exceeds maximum {}",
                    records.len(),
                    MAX_ABLATION_BATCH_RECORDS
                ),
            ));
        }
        records.iter().map(validate_ablation_record).collect()
    } else if trimmed.starts_with('{') {
        Ok(vec![decode_ablation_record_json(trimmed.as_bytes())?])
    } else {
        Err(AblationError::invalid_json(
            "expected_json_object_or_array",
            "expected JSON object or array of ablation records",
        ))
    }
}

fn classify_metric_interaction(
    metric: InterferenceMetric,
    m0: i64,
    m_a: i64,
    m_b: i64,
    m_ab: i64,
    additive_band_bps: u32,
) -> Result<MetricInterference, AblationError> {
    // Delta_AB = M_AB - M_A - M_B + M_0 (exact checked i128 -> i64).
    let delta_i128 = i128::from(m_ab)
        .checked_sub(i128::from(m_a))
        .and_then(|v| v.checked_sub(i128::from(m_b)))
        .and_then(|v| v.checked_add(i128::from(m0)))
        .ok_or_else(|| AblationError::overflow("pairwise interaction term overflow"))?;
    let delta = i64::try_from(delta_i128)
        .map_err(|_| AblationError::overflow("pairwise interaction term overflows i64"))?;

    let delta_bps = if m0 == 0 {
        None
    } else {
        let base = i128::from(m0);
        let scaled = delta_i128
            .checked_mul(10_000)
            .ok_or_else(|| AblationError::overflow("delta_bps numerator overflow"))?;
        let half = base / 2;
        let adjusted = if scaled >= 0 {
            scaled.checked_add(half)
        } else {
            scaled.checked_sub(half)
        }
        .ok_or_else(|| AblationError::overflow("delta_bps rounding overflow"))?;
        let q = adjusted / base;
        let q_i64 =
            i64::try_from(q).map_err(|_| AblationError::overflow("delta_bps overflows i64"))?;
        Some(q_i64)
    };

    let polarity = metric.polarity();
    let in_additive_band = if delta_i128 == 0 {
        true
    } else if additive_band_bps == 0 || m0 == 0 {
        false
    } else {
        let lhs = delta_i128
            .unsigned_abs()
            .checked_mul(10_000)
            .ok_or_else(|| AblationError::overflow("additive deadband lhs overflow"))?;
        let rhs = i128::from(m0)
            .unsigned_abs()
            .checked_mul(u128::from(additive_band_bps))
            .ok_or_else(|| AblationError::overflow("additive deadband rhs overflow"))?;
        lhs <= rhs
    };

    let classification = if in_additive_band {
        InterferenceClass::Additive
    } else {
        let favorable = match polarity {
            MetricPolarity::HigherIsBetter => delta_i128 > 0,
            MetricPolarity::LowerIsBetter => delta_i128 < 0,
        };
        if favorable {
            InterferenceClass::Constructive
        } else {
            InterferenceClass::Destructive
        }
    };

    Ok(MetricInterference {
        metric,
        polarity,
        unit: metric.unit().to_owned(),
        baseline: m0,
        solo_a: m_a,
        solo_b: m_b,
        combined: m_ab,
        delta,
        delta_bps,
        classification,
    })
}

fn summarize_pair_classification(
    primary_throughput_class: InterferenceClass,
    primary_energy_class: InterferenceClass,
    constructive_metrics: usize,
    destructive_metrics: usize,
) -> InterferenceClass {
    if constructive_metrics == 0 && destructive_metrics == 0 {
        InterferenceClass::Additive
    } else if destructive_metrics == 0 {
        InterferenceClass::Constructive
    } else if constructive_metrics == 0 {
        InterferenceClass::Destructive
    } else if primary_throughput_class != InterferenceClass::Additive {
        primary_throughput_class
    } else if primary_energy_class != InterferenceClass::Additive {
        primary_energy_class
    } else if constructive_metrics > destructive_metrics {
        InterferenceClass::Constructive
    } else {
        InterferenceClass::Destructive
    }
}

/// Computes the deterministic pairwise constructive/destructive hardware interference
/// matrix across a 4-rung ablation suite.
///
/// For each pairwise record `[A, B]` (with canonical order `A < B`), requires the
/// baseline `[]` (`M_0`) and both solo runs `[A]` (`M_A`) and `[B]` (`M_B`), then
/// computes `Delta_AB = M_AB - M_A - M_B + M_0` across all eight metrics in exact
/// checked integer micro-units / basis points.
///
/// Complexity: `O(R log R + P * M)` time and `O(R + P * M)` space for `R` records,
/// `P` pairs, and `M = 8` metrics.
pub fn analyze_pairwise_interference(
    records: &[AblationRecord],
    additive_band_bps: u32,
) -> Result<InterferenceMatrix, AblationError> {
    if additive_band_bps > MAX_ADDITIVE_BAND_BPS {
        return Err(AblationError::domain(
            "additive_band_out_of_bounds",
            format!(
                "additive_band_bps {additive_band_bps} exceeds maximum {MAX_ADDITIVE_BAND_BPS}"
            ),
        ));
    }
    if records.is_empty() {
        return Err(AblationError::domain(
            "empty_batch",
            "interference analysis requires at least baseline, solo, and pairwise records",
        ));
    }
    if records.len() > MAX_ABLATION_BATCH_RECORDS {
        return Err(AblationError::domain(
            "batch_too_large",
            format!(
                "record count {} exceeds maximum {}",
                records.len(),
                MAX_ABLATION_BATCH_RECORDS
            ),
        ));
    }

    let mut by_patterns: BTreeMap<Vec<PostVonNeumannPattern>, NormalizedAblationRecord> =
        BTreeMap::new();
    for raw in records {
        let norm = validate_ablation_record(raw)?;
        let key = norm.active_patterns.clone();
        if by_patterns.insert(key.clone(), norm).is_some() {
            let label = if key.is_empty() {
                "baseline []".to_owned()
            } else {
                key.iter().map(|p| p.code()).collect::<Vec<_>>().join("+")
            };
            return Err(AblationError::domain(
                "duplicate_pattern_set",
                format!("duplicate ablation record for active_patterns `{label}`"),
            ));
        }
    }

    let baseline = by_patterns.get(&Vec::new()).ok_or_else(|| {
        AblationError::domain(
            "missing_baseline",
            "missing Rung-0 baseline record with empty active_patterns []",
        )
    })?;

    let mut solo_record_count = 0usize;
    let mut pairwise_keys: Vec<(PostVonNeumannPattern, PostVonNeumannPattern)> = Vec::new();
    let mut higher_order_record_count = 0usize;

    for patterns in by_patterns.keys() {
        match patterns.len() {
            0 => {}
            1 => solo_record_count += 1,
            2 => pairwise_keys.push((patterns[0], patterns[1])),
            _ => higher_order_record_count += 1,
        }
    }

    if pairwise_keys.is_empty() {
        return Err(AblationError::domain(
            "no_pairwise_runs",
            "interference analysis requires at least one 2-pattern pairwise ablation record",
        ));
    }

    let mut pairs = Vec::with_capacity(pairwise_keys.len());
    let mut constructive_pairs = 0usize;
    let mut destructive_pairs = 0usize;
    let mut additive_pairs = 0usize;

    for (pat_a, pat_b) in pairwise_keys {
        let solo_a = by_patterns.get(&vec![pat_a]).ok_or_else(|| {
            AblationError::domain(
                "missing_solo_run",
                format!(
                    "missing solo run [{}] required for pair ({}, {})",
                    pat_a.code(),
                    pat_a.code(),
                    pat_b.code()
                ),
            )
        })?;
        let solo_b = by_patterns.get(&vec![pat_b]).ok_or_else(|| {
            AblationError::domain(
                "missing_solo_run",
                format!(
                    "missing solo run [{}] required for pair ({}, {})",
                    pat_b.code(),
                    pat_a.code(),
                    pat_b.code()
                ),
            )
        })?;
        let combined = by_patterns
            .get(&vec![pat_a, pat_b])
            .expect("pairwise key came from by_patterns");

        let mut metrics = Vec::with_capacity(InterferenceMetric::ALL.len());
        let mut constructive_metrics = 0usize;
        let mut destructive_metrics = 0usize;
        let mut additive_metrics = 0usize;
        let mut primary_throughput_class = InterferenceClass::Additive;
        let mut primary_energy_class = InterferenceClass::Additive;

        for metric in InterferenceMetric::ALL {
            let m0 = baseline.metric_value(metric)?;
            let ma = solo_a.metric_value(metric)?;
            let mb = solo_b.metric_value(metric)?;
            let mab = combined.metric_value(metric)?;
            let entry = classify_metric_interaction(metric, m0, ma, mb, mab, additive_band_bps)?;
            match entry.classification {
                InterferenceClass::Constructive => constructive_metrics += 1,
                InterferenceClass::Destructive => destructive_metrics += 1,
                InterferenceClass::Additive => additive_metrics += 1,
            }
            if metric == InterferenceMetric::EffectiveTokS {
                primary_throughput_class = entry.classification;
            }
            if metric == InterferenceMetric::MjPerVerifiedTask {
                primary_energy_class = entry.classification;
            }
            metrics.push(entry);
        }

        let overall_classification = summarize_pair_classification(
            primary_throughput_class,
            primary_energy_class,
            constructive_metrics,
            destructive_metrics,
        );
        match overall_classification {
            InterferenceClass::Constructive => constructive_pairs += 1,
            InterferenceClass::Destructive => destructive_pairs += 1,
            InterferenceClass::Additive => additive_pairs += 1,
        }

        pairs.push(PairwiseInterferenceEntry {
            pattern_a: pat_a,
            pattern_b: pat_b,
            overall_classification,
            primary_throughput_class,
            primary_energy_class,
            constructive_metrics,
            destructive_metrics,
            additive_metrics,
            metrics,
        });
    }

    let matrix_sha256 = hash_matrix(additive_band_bps, baseline.rung_id, &pairs);

    Ok(InterferenceMatrix {
        additive_band_bps,
        baseline_rung_id: baseline.rung_id,
        total_records: by_patterns.len(),
        solo_record_count,
        pairwise_record_count: pairs.len(),
        higher_order_record_count,
        constructive_pairs,
        destructive_pairs,
        additive_pairs,
        pairs,
        matrix_sha256,
    })
}

/// Strictly decodes a JSON array of [`AblationRecord`] or an
/// [`InterferenceAnalysisRequest`] object and computes the pairwise interference
/// matrix (fail-closed).
///
/// Complexity: `O(N + R log R + P * M)` time and `O(N + R + P * M)` space.
pub fn decode_and_analyze_interference_json(
    raw: &[u8],
    additive_band_bps_override: Option<u32>,
) -> Result<InterferenceMatrix, AblationError> {
    let trimmed = prepare_json_str(raw)?;
    if trimmed.starts_with('[') {
        let records: Vec<AblationRecord> = serde_json::from_str(trimmed).map_err(|e| {
            AblationError::invalid_json("invalid_json", format!("malformed JSON array: {e}"))
        })?;
        analyze_pairwise_interference(&records, additive_band_bps_override.unwrap_or(0))
    } else if trimmed.starts_with('{') {
        let req: InterferenceAnalysisRequest = serde_json::from_str(trimmed).map_err(|e| {
            AblationError::invalid_json("invalid_json", format!("malformed JSON request: {e}"))
        })?;
        if req.additive_band_bps > MAX_ADDITIVE_BAND_BPS {
            return Err(AblationError::domain(
                "additive_band_out_of_bounds",
                format!(
                    "additive_band_bps {} exceeds maximum {MAX_ADDITIVE_BAND_BPS}",
                    req.additive_band_bps
                ),
            ));
        }
        let band = additive_band_bps_override.unwrap_or(req.additive_band_bps);
        analyze_pairwise_interference(&req.records, band)
    } else {
        Err(AblationError::invalid_json(
            "expected_json_object_or_array",
            "expected JSON array of ablation records or interference request object",
        ))
    }
}
