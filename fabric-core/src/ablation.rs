//! Sans-I/O Non-Von-Neumann 4-rung ablation ingestion and pairwise hardware
//! interference matrix analyzer.
//!
//! All arithmetic runs in deterministic checked integer micro-units, nanoseconds
//! per token, microjoules per task, and basis points over ordered `BTreeMap` /
//! `BTreeSet` collections with zero ambient I/O, zero `HashMap`/`HashSet`
//! iteration, zero float arithmetic in interaction/log coupling, and zero vendor
//! identifiers.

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
/// Default physical noise-floor additive deadband in basis points (`0.50% = 50 bps`).
pub const DEFAULT_ADDITIVE_BAND_BPS: u32 = 50;
/// Fixed-point integer scale for continuous telemetry rates (`1.0 = 1,000,000`).
pub const MICRO_UNITS_SCALE: u64 = 1_000_000;
/// Exact integer numerator converting `micro_tok_s` to `ns_per_tok`:
/// `10^9 ns/s * 10^6 micro_tok/tok = 10^15`.
pub const NS_PER_TOK_RECIPROCAL_NUMERATOR: u128 = 1_000_000_000_000_000;
/// Minimum distinct latencies required to verify unpinned live dual-rail silicon power.
const MIN_DISTINCT_LATENCIES_FOR_LIVE_POWER: usize = 3;
/// Constant-power detection tolerance denominator (`1 / 2_000 = 0.05%`).
const CONSTANT_POWER_TOLERANCE_DENOM: u128 = 2_000;
/// Q32 fixed-point constant `round(10_000 * ln(2) * 2^32)`.
const TEN_THOUSAND_LN2_Q32: u128 = 29_770_444_718_167;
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

/// Primary physical analysis coordinate for pairwise interference evaluation (`W13-H7`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum InterferenceCoordinate {
    /// Reciprocal-biased throughput rate (`micro_tok_s`, higher is better; Wave 12 legacy).
    ThroughputMicroTokS,
    /// Exact additive effective latency (`ns_per_tok = 10^15 / effective_tok_s_micro`, lower is better).
    #[default]
    AdditiveEffectiveNsPerTok,
    /// Exact additive raw latency (`ns_per_tok = 10^15 / raw_tok_s_micro`, lower is better).
    AdditiveRawNsPerTok,
    /// Dual-rail unpinned silicon energy (`gpu_nvml_uj_per_task + cpu_rapl_uj_per_task`, lower is better).
    DualRailSiliconUjPerTask,
    /// Hardware last-level-cache load misses (`count`, lower is better).
    LlcLoadMisses,
}

impl InterferenceCoordinate {
    /// Returns whether higher or lower values represent hardware improvement (`O(1)`).
    #[must_use]
    pub const fn polarity(self) -> MetricPolarity {
        match self {
            Self::ThroughputMicroTokS => MetricPolarity::HigherIsBetter,
            Self::AdditiveEffectiveNsPerTok
            | Self::AdditiveRawNsPerTok
            | Self::DualRailSiliconUjPerTask
            | Self::LlcLoadMisses => MetricPolarity::LowerIsBetter,
        }
    }

    /// Returns the exact integer storage unit for this coordinate (`O(1)`).
    #[must_use]
    pub const fn unit(self) -> &'static str {
        match self {
            Self::ThroughputMicroTokS => "micro_tok_s",
            Self::AdditiveEffectiveNsPerTok | Self::AdditiveRawNsPerTok => "ns_per_tok",
            Self::DualRailSiliconUjPerTask => "uj_per_task",
            Self::LlcLoadMisses => "count",
        }
    }

    /// Returns the canonical snake_case wire name (`O(1)`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ThroughputMicroTokS => "throughput_micro_tok_s",
            Self::AdditiveEffectiveNsPerTok => "additive_effective_ns_per_tok",
            Self::AdditiveRawNsPerTok => "additive_raw_ns_per_tok",
            Self::DualRailSiliconUjPerTask => "dual_rail_silicon_uj_per_task",
            Self::LlcLoadMisses => "llc_load_misses",
        }
    }

    /// Returns the canonical kebab-case CLI flag value (`O(1)`).
    #[must_use]
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::ThroughputMicroTokS => "throughput-tok-s",
            Self::AdditiveEffectiveNsPerTok => "additive-ns",
            Self::AdditiveRawNsPerTok => "additive-raw-ns",
            Self::DualRailSiliconUjPerTask => "dual-rail-uj",
            Self::LlcLoadMisses => "llc-load-misses",
        }
    }

    /// Returns the [`InterferenceMetric`] corresponding to this primary coordinate (`O(1)`).
    #[must_use]
    pub const fn primary_metric(self) -> InterferenceMetric {
        match self {
            Self::ThroughputMicroTokS => InterferenceMetric::EffectiveTokS,
            Self::AdditiveEffectiveNsPerTok => InterferenceMetric::EffectiveNsPerTok,
            Self::AdditiveRawNsPerTok => InterferenceMetric::RawNsPerTok,
            Self::DualRailSiliconUjPerTask => InterferenceMetric::DualRailSiliconUjPerTask,
            Self::LlcLoadMisses => InterferenceMetric::LlcLoadMisses,
        }
    }
}

impl fmt::Display for InterferenceCoordinate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for InterferenceCoordinate {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "additive-ns"
            | "additive-effective-ns"
            | "additive-effective-ns-per-tok"
            | "additive_effective_ns_per_tok" => Ok(Self::AdditiveEffectiveNsPerTok),
            "additive-raw-ns" | "additive-raw-ns-per-tok" | "additive_raw_ns_per_tok" => {
                Ok(Self::AdditiveRawNsPerTok)
            }
            "throughput-tok-s" | "throughput-micro-tok-s" | "throughput_micro_tok_s" => {
                Ok(Self::ThroughputMicroTokS)
            }
            "dual-rail-uj" | "dual-rail-silicon-uj-per-task" | "dual_rail_silicon_uj_per_task" => {
                Ok(Self::DualRailSiliconUjPerTask)
            }
            "llc-load-misses" | "llc-misses" | "llc_load_misses" => Ok(Self::LlcLoadMisses),
            _ => Err(
                "unsupported coordinate (expected additive-ns, additive-raw-ns, throughput-tok-s, dual-rail-uj, or llc-load-misses)",
            ),
        }
    }
}

/// Configuration options for pairwise hardware interference analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterferenceAnalysisOptions {
    pub coordinate: InterferenceCoordinate,
    pub additive_band_bps: u32,
    pub require_live_joules: bool,
}

impl Default for InterferenceAnalysisOptions {
    fn default() -> Self {
        Self {
            coordinate: InterferenceCoordinate::AdditiveEffectiveNsPerTok,
            additive_band_bps: DEFAULT_ADDITIVE_BAND_BPS,
            require_live_joules: false,
        }
    }
}

/// Hardware and throughput metrics evaluated in the pairwise interference matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterferenceMetric {
    EffectiveTokS,
    RawTokS,
    EffectiveNsPerTok,
    RawNsPerTok,
    MjPerVerifiedTask,
    DualRailSiliconUjPerTask,
    LlcLoadMisses,
    L1IcacheLoadMisses,
    CuLaunchCount,
    IoUringOverlapBps,
    TreewyZeroCopyRollbacks,
}

impl InterferenceMetric {
    /// Original eight throughput-space hardware metrics in deterministic canonical order (`O(1)`).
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

    /// Additive-coordinate hardware metrics replacing reciprocal `tok/s` with `ns/tok` (`O(1)`).
    pub const ADDITIVE_BASE: [Self; 8] = [
        Self::EffectiveNsPerTok,
        Self::RawNsPerTok,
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
            Self::EffectiveNsPerTok
            | Self::RawNsPerTok
            | Self::MjPerVerifiedTask
            | Self::DualRailSiliconUjPerTask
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
            Self::EffectiveNsPerTok | Self::RawNsPerTok => "ns_per_tok",
            Self::MjPerVerifiedTask => "micro_mj",
            Self::DualRailSiliconUjPerTask => "uj_per_task",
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
            Self::EffectiveNsPerTok => "effective_ns_per_tok",
            Self::RawNsPerTok => "raw_ns_per_tok",
            Self::MjPerVerifiedTask => "mj_per_verified_task",
            Self::DualRailSiliconUjPerTask => "dual_rail_silicon_uj_per_task",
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

fn deserialize_non_null_opt_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    u64::deserialize(deserializer).map(Some)
}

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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_non_null_opt_u64"
    )]
    pub gpu_nvml_uj_per_task: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_non_null_opt_u64"
    )]
    pub cpu_rapl_uj_per_task: Option<u64>,
}

const fn default_additive_band_bps() -> u32 {
    DEFAULT_ADDITIVE_BAND_BPS
}

/// Optional JSON envelope for `fabric analyze-interference` supporting explicit
/// `coordinate`, `additive_band_bps`, and `require_live_joules` fields
/// (fail-closed unknown-field rejection).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterferenceAnalysisRequest {
    pub records: Vec<AblationRecord>,
    #[serde(default = "default_additive_band_bps")]
    pub additive_band_bps: u32,
    #[serde(default)]
    pub coordinate: InterferenceCoordinate,
    #[serde(default)]
    pub require_live_joules: bool,
}

/// Validated, canonically ordered ablation record in exact integer micro-units,
/// additive `ns_per_tok`, dual-rail microjoules, and basis points.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_ns_per_tok: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_ns_per_tok: Option<u64>,
    pub mj_per_verified_task_micro: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_nvml_uj_per_task: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_rapl_uj_per_task: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dual_rail_silicon_uj_per_task: Option<u64>,
    pub verification_yield_bps: u32,
    pub record_sha256: String,
}

impl NormalizedAblationRecord {
    fn metric_value(&self, metric: InterferenceMetric) -> Result<i64, AblationError> {
        let raw = match metric {
            InterferenceMetric::EffectiveTokS => self.effective_tok_s_micro,
            InterferenceMetric::RawTokS => self.raw_tok_s_micro,
            InterferenceMetric::EffectiveNsPerTok => {
                self.effective_ns_per_tok.ok_or_else(|| {
                    AblationError::domain(
                        "zero_throughput_rate",
                        "effective_tok_s must be > 0 to compute additive effective_ns_per_tok",
                    )
                })?
            }
            InterferenceMetric::RawNsPerTok => self.raw_ns_per_tok.ok_or_else(|| {
                AblationError::domain(
                    "zero_throughput_rate",
                    "raw_tok_s must be > 0 to compute additive raw_ns_per_tok",
                )
            })?,
            InterferenceMetric::MjPerVerifiedTask => self.mj_per_verified_task_micro,
            InterferenceMetric::DualRailSiliconUjPerTask => {
                self.dual_rail_silicon_uj_per_task.ok_or_else(|| {
                    AblationError::domain(
                        "missing_dual_rail_joules",
                        "both gpu_nvml_uj_per_task and cpu_rapl_uj_per_task are required",
                    )
                })?
            }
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
///
/// - `delta` and `delta_bps` retain raw coordinate sign (`M_AB - M_A - M_B + M_0`).
/// - `sigma_bps` and `delta_log_bps` fold metric utility polarity (`s = +1` for
///   `HigherIsBetter`, `s = -1` for `LowerIsBetter`) so positive always indicates
///   constructive synergy and negative always indicates destructive interference.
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
    pub sigma_bps: Option<i64>,
    pub delta_log_bps: Option<i64>,
    pub classification: InterferenceClass,
}

/// Complete pairwise interference assessment for an ordered pattern pair `(pattern_a, pattern_b)`.
///
/// Top-level `baseline`, `solo_a`, `solo_b`, `combined`, `delta_ab`, `delta_bps`,
/// `sigma_bps`, and `delta_log_bps` report the selected primary [`InterferenceCoordinate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairwiseInterferenceEntry {
    pub pattern_a: PostVonNeumannPattern,
    pub pattern_b: PostVonNeumannPattern,
    pub coordinate: InterferenceCoordinate,
    pub baseline: i64,
    pub solo_a: i64,
    pub solo_b: i64,
    pub combined: i64,
    pub delta_ab: i64,
    pub delta_bps: Option<i64>,
    pub sigma_bps: Option<i64>,
    pub delta_log_bps: Option<i64>,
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
    pub coordinate: InterferenceCoordinate,
    pub additive_band_bps: u32,
    pub unpinned_power_verified: bool,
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

/// Exact checked integer reciprocal conversion from micro-tokens/sec to nanoseconds/token:
/// `ns_per_tok = 1_000_000_000_000_000_u128 / rate_micro_tok_s` (failing closed on `rate == 0`).
///
/// Complexity: `O(1)` time and `O(1)` space.
pub fn throughput_micro_to_ns_per_tok(rate_micro_tok_s: u64) -> Result<u64, AblationError> {
    if rate_micro_tok_s == 0 {
        return Err(AblationError::domain(
            "zero_throughput_rate",
            "cannot convert 0 micro_tok/s to additive ns/tok",
        ));
    }
    let ns = NS_PER_TOK_RECIPROCAL_NUMERATOR / u128::from(rate_micro_tok_s);
    let ns_u64 = u64::try_from(ns)
        .map_err(|_| AblationError::overflow("ns_per_tok reciprocal overflows u64"))?;
    check_counter_bound("ns_per_tok", ns_u64)
}

fn round_div_i128(num: i128, den: i128) -> Result<i64, AblationError> {
    if den <= 0 {
        return Err(AblationError::overflow("non-positive rounding denominator"));
    }
    let half = den / 2;
    let adjusted = if num >= 0 {
        num.checked_add(half)
    } else {
        num.checked_sub(half)
    }
    .ok_or_else(|| AblationError::overflow("rounded ratio numerator overflow"))?;
    let q = adjusted / den;
    i64::try_from(q).map_err(|_| AblationError::overflow("rounded ratio overflows i64"))
}

/// Zero-float checked integer fixed-point `round(10_000 * ln(hi / lo))` for `hi > lo > 0`.
///
/// Uses exact exponent alignment plus 32-step binary squaring in Q60 fixed-point
/// (`O(1)` time, `O(1)` stack space, `< 1e-4` bps error, zero floats, zero `unsafe`).
fn ln_ratio_ge_one_bps(hi: u128, lo: u128) -> Result<i64, AblationError> {
    const ONE_Q60: u128 = 1u128 << 60;
    const TWO_Q60: u128 = 1u128 << 61;

    let bit_diff = lo.leading_zeros().saturating_sub(hi.leading_zeros());
    let (mut k, lo_shifted) = if let Some(shifted) = lo.checked_shl(bit_diff)
        && hi >= shifted
    {
        (bit_diff, shifted)
    } else {
        let k_alt = bit_diff
            .checked_sub(1)
            .ok_or_else(|| AblationError::overflow("log2 integer exponent underflow"))?;
        let shifted = lo
            .checked_shl(k_alt)
            .ok_or_else(|| AblationError::overflow("log2 shift overflow"))?;
        (k_alt, shifted)
    };

    let hi_bits = 128 - hi.leading_zeros();
    let (hi_s, lo_s) = if hi_bits > 64 {
        let shift = hi_bits - 64;
        (hi >> shift, lo_shifted >> shift)
    } else {
        (hi, lo_shifted)
    };
    if lo_s == 0 {
        return Err(AblationError::overflow(
            "normalized log2 denominator is zero",
        ));
    }

    let mut x = hi_s
        .checked_shl(60)
        .and_then(|v| v.checked_add(lo_s >> 1))
        .ok_or_else(|| AblationError::overflow("log2 Q60 scaling overflow"))?
        / lo_s;
    if x < ONE_Q60 {
        x = ONE_Q60;
    } else if x >= TWO_Q60 {
        k = k
            .checked_add(1)
            .ok_or_else(|| AblationError::overflow("log2 carry overflow"))?;
        x = ONE_Q60;
    }

    let mut frac: u128 = 0;
    for bit in (0..32u32).rev() {
        let sq = x
            .checked_mul(x)
            .ok_or_else(|| AblationError::overflow("log2 Q60 squaring overflow"))?;
        x = sq >> 60;
        if x >= TWO_Q60 {
            frac |= 1u128 << bit;
            x >>= 1;
        }
    }

    let log2_q32 = (u128::from(k) << 32) | frac;
    let prod = log2_q32
        .checked_mul(TEN_THOUSAND_LN2_Q32)
        .ok_or_else(|| AblationError::overflow("delta_log_bps scaling overflow"))?;
    let rounded = prod
        .checked_add(1u128 << 63)
        .ok_or_else(|| AblationError::overflow("delta_log_bps rounding overflow"))?
        >> 64;
    i64::try_from(rounded).map_err(|_| AblationError::overflow("delta_log_bps overflows i64"))
}

/// Computes deterministic zero-float integer fixed-point log-multiplicative coupling
/// `Delta_AB^log = s * round(10_000 * ln((M_AB * M_0) / (M_A * M_B)))` in basis points.
///
/// Returns `Ok(None)` when any term is `<= 0`. Polarity `s` is `+1` for
/// [`MetricPolarity::HigherIsBetter`] and `-1` for [`MetricPolarity::LowerIsBetter`],
/// so positive values always represent constructive synergy and negative values
/// represent destructive interference.
///
/// Complexity: `O(1)` time (fixed 32-step integer squaring) and `O(1)` space.
pub fn compute_delta_log_bps(
    polarity: MetricPolarity,
    m0: i64,
    m_a: i64,
    m_b: i64,
    m_ab: i64,
) -> Result<Option<i64>, AblationError> {
    if m0 <= 0 || m_a <= 0 || m_b <= 0 || m_ab <= 0 {
        return Ok(None);
    }
    let num = u128::from(m_ab as u64)
        .checked_mul(u128::from(m0 as u64))
        .ok_or_else(|| AblationError::overflow("delta_log_bps numerator overflow"))?;
    let den = u128::from(m_a as u64)
        .checked_mul(u128::from(m_b as u64))
        .ok_or_else(|| AblationError::overflow("delta_log_bps denominator overflow"))?;
    if num == den {
        return Ok(Some(0));
    }
    let (hi, lo, ratio_sign) = if num > den {
        (num, den, 1i64)
    } else {
        (den, num, -1i64)
    };
    let mag_bps = ln_ratio_ge_one_bps(hi, lo)?;
    let pol_sign = match polarity {
        MetricPolarity::HigherIsBetter => 1i64,
        MetricPolarity::LowerIsBetter => -1i64,
    };
    let signed = mag_bps
        .checked_mul(ratio_sign)
        .and_then(|v| v.checked_mul(pol_sign))
        .ok_or_else(|| AblationError::overflow("delta_log_bps signed overflow"))?;
    Ok(Some(signed))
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

fn push_opt_u64(buf: &mut Vec<u8>, value: Option<u64>) {
    match value {
        Some(v) => {
            buf.push(1);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        None => buf.push(0),
    }
}

fn push_opt_i64(buf: &mut Vec<u8>, value: Option<i64>) {
    match value {
        Some(v) => {
            buf.push(1);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        None => buf.push(0),
    }
}

fn hash_normalized_record(
    record: &AblationRecord,
    patterns: &[PostVonNeumannPattern],
    raw_tok_s_micro: u64,
    effective_tok_s_micro: u64,
    mj_per_verified_task_micro: u64,
    gpu_nvml_uj_per_task: Option<u64>,
    cpu_rapl_uj_per_task: Option<u64>,
) -> String {
    let mut buf = Vec::with_capacity(160);
    buf.extend_from_slice(b"FABRIC_ABLATION_V2\0");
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
    push_opt_u64(&mut buf, gpu_nvml_uj_per_task);
    push_opt_u64(&mut buf, cpu_rapl_uj_per_task);
    hex_encode_32(&sha256_bytes(&buf))
}

fn hash_matrix(
    coordinate: InterferenceCoordinate,
    additive_band_bps: u32,
    unpinned_power_verified: bool,
    baseline_rung_id: u8,
    pairs: &[PairwiseInterferenceEntry],
) -> String {
    let mut buf = Vec::with_capacity(96 + pairs.len() * 192);
    buf.extend_from_slice(b"FABRIC_INTERFERENCE_MATRIX_V2\0");
    buf.extend_from_slice(coordinate.name().as_bytes());
    buf.push(0);
    buf.extend_from_slice(&additive_band_bps.to_le_bytes());
    buf.push(u8::from(unpinned_power_verified));
    buf.push(baseline_rung_id);
    buf.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for pair in pairs {
        buf.extend_from_slice(pair.pattern_a.code().as_bytes());
        buf.push(b',');
        buf.extend_from_slice(pair.pattern_b.code().as_bytes());
        buf.push(0);
        buf.extend_from_slice(&pair.delta_ab.to_le_bytes());
        push_opt_i64(&mut buf, pair.delta_bps);
        push_opt_i64(&mut buf, pair.sigma_bps);
        push_opt_i64(&mut buf, pair.delta_log_bps);
        let overall = match pair.overall_classification {
            InterferenceClass::Constructive => 1u8,
            InterferenceClass::Destructive => 2u8,
            InterferenceClass::Additive => 0u8,
        };
        buf.push(overall);
        for m in &pair.metrics {
            buf.extend_from_slice(m.metric.name().as_bytes());
            buf.push(0);
            buf.extend_from_slice(&m.baseline.to_le_bytes());
            buf.extend_from_slice(&m.solo_a.to_le_bytes());
            buf.extend_from_slice(&m.solo_b.to_le_bytes());
            buf.extend_from_slice(&m.combined.to_le_bytes());
            buf.extend_from_slice(&m.delta.to_le_bytes());
            push_opt_i64(&mut buf, m.delta_bps);
            push_opt_i64(&mut buf, m.sigma_bps);
            push_opt_i64(&mut buf, m.delta_log_bps);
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

/// Validates and canonicalizes one [`AblationRecord`] into exact integer micro-units,
/// additive `ns_per_tok`, and dual-rail silicon microjoules.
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

    let gpu_nvml_uj_per_task = match record.gpu_nvml_uj_per_task {
        Some(v) => Some(check_counter_bound("gpu_nvml_uj_per_task", v)?),
        None => None,
    };
    let cpu_rapl_uj_per_task = match record.cpu_rapl_uj_per_task {
        Some(v) => Some(check_counter_bound("cpu_rapl_uj_per_task", v)?),
        None => None,
    };
    let dual_rail_silicon_uj_per_task = match (gpu_nvml_uj_per_task, cpu_rapl_uj_per_task) {
        (Some(gpu), Some(cpu)) => {
            let sum = gpu.checked_add(cpu).ok_or_else(|| {
                AblationError::overflow("dual_rail_silicon_uj_per_task addition overflow")
            })?;
            Some(check_counter_bound("dual_rail_silicon_uj_per_task", sum)?)
        }
        _ => None,
    };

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

    let raw_ns_per_tok = if raw_tok_s_micro == 0 {
        None
    } else {
        Some(throughput_micro_to_ns_per_tok(raw_tok_s_micro)?)
    };
    let effective_ns_per_tok = if effective_tok_s_micro == 0 {
        None
    } else {
        Some(throughput_micro_to_ns_per_tok(effective_tok_s_micro)?)
    };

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
        gpu_nvml_uj_per_task,
        cpu_rapl_uj_per_task,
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
        raw_ns_per_tok,
        effective_ns_per_tok,
        mj_per_verified_task_micro,
        gpu_nvml_uj_per_task,
        cpu_rapl_uj_per_task,
        dual_rail_silicon_uj_per_task,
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
        let scaled = delta_i128
            .checked_mul(10_000)
            .ok_or_else(|| AblationError::overflow("delta_bps numerator overflow"))?;
        Some(round_div_i128(scaled, i128::from(m0))?)
    };

    let polarity = metric.polarity();
    let utility_delta = match polarity {
        MetricPolarity::HigherIsBetter => delta_i128,
        MetricPolarity::LowerIsBetter => delta_i128
            .checked_neg()
            .ok_or_else(|| AblationError::overflow("utility delta negation overflow"))?,
    };

    let solo_a_effect = i128::from(m_a)
        .checked_sub(i128::from(m0))
        .ok_or_else(|| AblationError::overflow("solo_a effect overflow"))?
        .abs();
    let solo_b_effect = i128::from(m_b)
        .checked_sub(i128::from(m0))
        .ok_or_else(|| AblationError::overflow("solo_b effect overflow"))?
        .abs();
    let sigma_denom = solo_a_effect
        .checked_add(solo_b_effect)
        .ok_or_else(|| AblationError::overflow("sigma_bps denominator overflow"))?;
    let sigma_bps = if sigma_denom == 0 {
        None
    } else {
        let scaled = utility_delta
            .checked_mul(10_000)
            .ok_or_else(|| AblationError::overflow("sigma_bps numerator overflow"))?;
        Some(round_div_i128(scaled, sigma_denom)?)
    };

    let delta_log_bps = compute_delta_log_bps(polarity, m0, m_a, m_b, m_ab)?;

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
    } else if utility_delta > 0 {
        InterferenceClass::Constructive
    } else {
        InterferenceClass::Destructive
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
        sigma_bps,
        delta_log_bps,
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

/// Checks dual-rail NVML + RAPL completeness and verifies across `>= 3` records with
/// distinct latencies that implied system power (`total_uj * effective_tok_s`) is not
/// locked to a synthetic constant (`max_power - min_power <= max_power / 2_000`).
///
/// Returns `(all_dual_rail_present, unpinned_power_verified)`.
fn verify_dual_rail_power(
    by_patterns: &BTreeMap<Vec<PostVonNeumannPattern>, NormalizedAblationRecord>,
    options: InterferenceAnalysisOptions,
) -> Result<(bool, bool), AblationError> {
    let all_present = by_patterns
        .values()
        .all(|r| r.dual_rail_silicon_uj_per_task.is_some());

    if !all_present {
        if options.coordinate == InterferenceCoordinate::DualRailSiliconUjPerTask
            || options.require_live_joules
        {
            return Err(AblationError::domain(
                "missing_dual_rail_joules",
                "both gpu_nvml_uj_per_task and cpu_rapl_uj_per_task must be present on all records",
            ));
        }
        return Ok((false, false));
    }

    let mut distinct_latencies = BTreeSet::new();
    let mut min_power: Option<u128> = None;
    let mut max_power: Option<u128> = None;

    for rec in by_patterns.values() {
        let total_uj = rec
            .dual_rail_silicon_uj_per_task
            .expect("all_present checked");
        let Some(eff_ns) = rec.effective_ns_per_tok else {
            if options.require_live_joules {
                return Err(AblationError::domain(
                    "zero_throughput_rate",
                    "effective_tok_s must be > 0 when --require-live-joules is set",
                ));
            }
            return Ok((true, false));
        };
        if total_uj == 0 {
            if options.require_live_joules {
                return Err(AblationError::domain(
                    "synthetic_constant_power",
                    "live dual-rail energy (gpu_nvml_uj_per_task + cpu_rapl_uj_per_task) must be > 0",
                ));
            }
            return Ok((true, false));
        }
        distinct_latencies.insert(eff_ns);
        let implied_power = u128::from(total_uj)
            .checked_mul(u128::from(rec.effective_tok_s_micro))
            .ok_or_else(|| AblationError::overflow("implied dual-rail system power overflow"))?;
        min_power = Some(min_power.map_or(implied_power, |m| m.min(implied_power)));
        max_power = Some(max_power.map_or(implied_power, |m| m.max(implied_power)));
    }

    if distinct_latencies.len() < MIN_DISTINCT_LATENCIES_FOR_LIVE_POWER {
        if options.require_live_joules {
            return Err(AblationError::domain(
                "insufficient_distinct_latencies",
                format!(
                    "--require-live-joules requires at least {MIN_DISTINCT_LATENCIES_FOR_LIVE_POWER} records with distinct latencies (found {})",
                    distinct_latencies.len()
                ),
            ));
        }
        return Ok((true, false));
    }

    let min_p = min_power.unwrap_or(0);
    let max_p = max_power.unwrap_or(0);
    let spread = max_p.saturating_sub(min_p);
    let constant_threshold = max_p / CONSTANT_POWER_TOLERANCE_DENOM;

    if max_p == 0 || spread <= constant_threshold {
        if options.require_live_joules {
            return Err(AblationError::domain(
                "synthetic_constant_power",
                "implied dual-rail system power (total_uj * effective_tok_s) is locked within 0.05% across distinct latencies",
            ));
        }
        return Ok((true, false));
    }

    Ok((true, true))
}

fn metrics_for_analysis(
    coordinate: InterferenceCoordinate,
    all_dual_rail_present: bool,
    all_eff_positive: bool,
    all_raw_positive: bool,
) -> Vec<InterferenceMetric> {
    let mut list = match coordinate {
        InterferenceCoordinate::ThroughputMicroTokS => InterferenceMetric::ALL.to_vec(),
        InterferenceCoordinate::AdditiveEffectiveNsPerTok => {
            InterferenceMetric::ADDITIVE_BASE.to_vec()
        }
        InterferenceCoordinate::AdditiveRawNsPerTok => {
            let mut m = Vec::with_capacity(9);
            if all_eff_positive {
                m.push(InterferenceMetric::EffectiveNsPerTok);
            }
            m.push(InterferenceMetric::RawNsPerTok);
            m.push(InterferenceMetric::MjPerVerifiedTask);
            m.push(InterferenceMetric::LlcLoadMisses);
            m.push(InterferenceMetric::L1IcacheLoadMisses);
            m.push(InterferenceMetric::CuLaunchCount);
            m.push(InterferenceMetric::IoUringOverlapBps);
            m.push(InterferenceMetric::TreewyZeroCopyRollbacks);
            m
        }
        InterferenceCoordinate::DualRailSiliconUjPerTask
        | InterferenceCoordinate::LlcLoadMisses => {
            let mut m = Vec::with_capacity(9);
            if all_eff_positive && all_raw_positive {
                m.extend_from_slice(&InterferenceMetric::ADDITIVE_BASE);
            } else {
                m.extend_from_slice(&InterferenceMetric::ALL);
            }
            m
        }
    };
    if all_dual_rail_present
        && (coordinate != InterferenceCoordinate::ThroughputMicroTokS)
        && !list.contains(&InterferenceMetric::DualRailSiliconUjPerTask)
    {
        list.push(InterferenceMetric::DualRailSiliconUjPerTask);
    }
    list
}

/// Computes the deterministic pairwise constructive/destructive hardware interference
/// matrix in legacy throughput (`micro_tok_s`) coordinates for Wave 12 callers.
///
/// For Wave 13 additive-coordinate de-biasing (`AdditiveEffectiveNsPerTok`,
/// `DEFAULT_ADDITIVE_BAND_BPS = 50`) and dual-rail silicon power verification, call
/// [`analyze_pairwise_interference_with_options`].
///
/// Complexity: `O(R log R + P * M)` time and `O(R + P * M)` space for `R` records,
/// `P` pairs, and `M <= 9` metrics.
pub fn analyze_pairwise_interference(
    records: &[AblationRecord],
    additive_band_bps: u32,
) -> Result<InterferenceMatrix, AblationError> {
    analyze_pairwise_interference_with_options(
        records,
        InterferenceAnalysisOptions {
            coordinate: InterferenceCoordinate::ThroughputMicroTokS,
            additive_band_bps,
            require_live_joules: false,
        },
    )
}

/// Computes the deterministic pairwise constructive/destructive hardware interference
/// matrix across a 4-rung ablation suite under explicit [`InterferenceAnalysisOptions`].
///
/// For each pairwise record `[A, B]` (with canonical order `A < B`), requires the
/// baseline `[]` (`M_0`) and both solo runs `[A]` (`M_A`) and `[B]` (`M_B`), then
/// computes `Delta_AB = M_AB - M_A - M_B + M_0`, `sigma_bps`, and zero-float integer
/// fixed-point `delta_log_bps` across all tracked metrics in checked integer units.
///
/// Complexity: `O(R log R + P * M)` time and `O(R + P * M)` space for `R` records,
/// `P` pairs, and `M <= 9` metrics.
pub fn analyze_pairwise_interference_with_options(
    records: &[AblationRecord],
    options: InterferenceAnalysisOptions,
) -> Result<InterferenceMatrix, AblationError> {
    let additive_band_bps = options.additive_band_bps;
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

    let (all_dual_rail_present, unpinned_power_verified) =
        verify_dual_rail_power(&by_patterns, options)?;

    let all_eff_positive = by_patterns
        .values()
        .all(|r| r.effective_ns_per_tok.is_some());
    let all_raw_positive = by_patterns.values().all(|r| r.raw_ns_per_tok.is_some());

    // Fail closed upfront when an additive latency coordinate encounters a zero rate
    // on any record in the batch (including higher-order records).
    if options.coordinate == InterferenceCoordinate::AdditiveEffectiveNsPerTok && !all_eff_positive
    {
        return Err(AblationError::domain(
            "zero_throughput_rate",
            "effective_tok_s must be > 0 for all records in additive_effective_ns_per_tok coordinate",
        ));
    }
    if options.coordinate == InterferenceCoordinate::AdditiveRawNsPerTok && !all_raw_positive {
        return Err(AblationError::domain(
            "zero_throughput_rate",
            "raw_tok_s must be > 0 for all records in additive_raw_ns_per_tok coordinate",
        ));
    }

    let metric_list = metrics_for_analysis(
        options.coordinate,
        all_dual_rail_present,
        all_eff_positive,
        all_raw_positive,
    );
    let primary_metric = options.coordinate.primary_metric();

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

        let mut metrics = Vec::with_capacity(metric_list.len());
        let mut constructive_metrics = 0usize;
        let mut destructive_metrics = 0usize;
        let mut additive_metrics = 0usize;
        let mut primary_throughput_class = InterferenceClass::Additive;
        let mut primary_energy_class = InterferenceClass::Additive;
        let mut primary_entry: Option<MetricInterference> = None;

        for &metric in &metric_list {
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
            if matches!(
                metric,
                InterferenceMetric::EffectiveTokS | InterferenceMetric::EffectiveNsPerTok
            ) {
                primary_throughput_class = entry.classification;
            }
            if metric == InterferenceMetric::DualRailSiliconUjPerTask
                || (metric == InterferenceMetric::MjPerVerifiedTask && !all_dual_rail_present)
            {
                primary_energy_class = entry.classification;
            }
            if metric == primary_metric {
                primary_entry = Some(entry.clone());
            }
            metrics.push(entry);
        }

        let primary = primary_entry.expect("primary coordinate metric is always evaluated");

        let overall_classification = match options.coordinate {
            InterferenceCoordinate::ThroughputMicroTokS => summarize_pair_classification(
                primary_throughput_class,
                primary_energy_class,
                constructive_metrics,
                destructive_metrics,
            ),
            InterferenceCoordinate::AdditiveEffectiveNsPerTok
            | InterferenceCoordinate::AdditiveRawNsPerTok
            | InterferenceCoordinate::DualRailSiliconUjPerTask
            | InterferenceCoordinate::LlcLoadMisses => primary.classification,
        };
        match overall_classification {
            InterferenceClass::Constructive => constructive_pairs += 1,
            InterferenceClass::Destructive => destructive_pairs += 1,
            InterferenceClass::Additive => additive_pairs += 1,
        }

        pairs.push(PairwiseInterferenceEntry {
            pattern_a: pat_a,
            pattern_b: pat_b,
            coordinate: options.coordinate,
            baseline: primary.baseline,
            solo_a: primary.solo_a,
            solo_b: primary.solo_b,
            combined: primary.combined,
            delta_ab: primary.delta,
            delta_bps: primary.delta_bps,
            sigma_bps: primary.sigma_bps,
            delta_log_bps: primary.delta_log_bps,
            overall_classification,
            primary_throughput_class,
            primary_energy_class,
            constructive_metrics,
            destructive_metrics,
            additive_metrics,
            metrics,
        });
    }

    let matrix_sha256 = hash_matrix(
        options.coordinate,
        additive_band_bps,
        unpinned_power_verified,
        baseline.rung_id,
        &pairs,
    );

    Ok(InterferenceMatrix {
        coordinate: options.coordinate,
        additive_band_bps,
        unpinned_power_verified,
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
/// matrix using Wave 13 defaults (`AdditiveEffectiveNsPerTok`, `DEFAULT_ADDITIVE_BAND_BPS = 50`).
///
/// Complexity: `O(N + R log R + P * M)` time and `O(N + R + P * M)` space.
pub fn decode_and_analyze_interference_json(
    raw: &[u8],
    additive_band_bps_override: Option<u32>,
) -> Result<InterferenceMatrix, AblationError> {
    decode_and_analyze_interference_json_with_options(raw, None, additive_band_bps_override, false)
}

/// Strictly decodes a JSON array of [`AblationRecord`] or an
/// [`InterferenceAnalysisRequest`] object and computes the pairwise interference
/// matrix with explicit coordinate, deadband, and live-joules overrides (fail-closed).
///
/// Complexity: `O(N + R log R + P * M)` time and `O(N + R + P * M)` space.
pub fn decode_and_analyze_interference_json_with_options(
    raw: &[u8],
    coordinate_override: Option<InterferenceCoordinate>,
    additive_band_bps_override: Option<u32>,
    require_live_joules_override: bool,
) -> Result<InterferenceMatrix, AblationError> {
    let trimmed = prepare_json_str(raw)?;
    if trimmed.starts_with('[') {
        let records: Vec<AblationRecord> = serde_json::from_str(trimmed).map_err(|e| {
            AblationError::invalid_json("invalid_json", format!("malformed JSON array: {e}"))
        })?;
        let options = InterferenceAnalysisOptions {
            coordinate: coordinate_override.unwrap_or_default(),
            additive_band_bps: additive_band_bps_override.unwrap_or(DEFAULT_ADDITIVE_BAND_BPS),
            require_live_joules: require_live_joules_override,
        };
        analyze_pairwise_interference_with_options(&records, options)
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
        let options = InterferenceAnalysisOptions {
            coordinate: coordinate_override.unwrap_or(req.coordinate),
            additive_band_bps: additive_band_bps_override.unwrap_or(req.additive_band_bps),
            require_live_joules: require_live_joules_override || req.require_live_joules,
        };
        analyze_pairwise_interference_with_options(&req.records, options)
    } else {
        Err(AblationError::invalid_json(
            "expected_json_object_or_array",
            "expected JSON array of ablation records or interference request object",
        ))
    }
}
