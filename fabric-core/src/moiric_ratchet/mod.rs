//! Sans-I/O monotonic Moiric promotion ratchet, UI responsiveness evaluator,
//! and empirical `MoE E_ext` escalation posture Pareto ranker
//! (`moiric-ratchet-and-ui-projector`).
//!
//! All evaluation and digest arithmetic runs strictly in lossless integer
//! micro-units and basis points with zero floats, zero `unsafe`, and zero
//! ambient I/O.

mod codec;
mod eval;
mod lexer;
mod pareto;

pub use codec::{decode_and_evaluate_moiric_ratchet_json, decode_moiric_ratchet_request_json};
pub use eval::evaluate_moiric_ratchet;

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Maximum accepted JSON payload size for bounded ratchet evaluation (`16 MiB`).
pub const MAX_MOIRIC_RATCHET_INPUT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of escalation posture entries in one evaluation request.
pub const MAX_ESCALATION_POSTURES: usize = 64;
/// Two-tier additive noise-floor deadband in basis points (`0.50% = 50 bps`).
pub const RATCHET_DEADBAND_BPS: u32 = 50;
/// Maximum allowed evaluation NLL regression in micro-nats (`0.0005` nats).
pub const MAX_EVAL_NLL_REGRESSION_MICRO_NATS: u64 = 500;
/// Minimum required free VRAM reserve while actively serving (`500 MiB`).
pub const MIN_SERVING_VRAM_FREE_MIB: u64 = 500;
/// Maximum UI frame p99 latency ceiling in microseconds (`16.667 ms` = 60 FPS).
pub const MAX_UI_FRAME_P99_US: u64 = 16_667;
/// Minimum physically valid SSE `p95 / p50` ratio in basis points (`1.00x`).
pub const MIN_SSE_P95_OVER_P50_BPS: u32 = 10_000;
/// Maximum acceptable SSE `p95 / p50` jitter ratio in basis points (`2.00x`).
pub const MAX_SSE_P95_OVER_P50_BPS: u32 = 20_000;

/// Monotonic ratchet verdict for candidate promotion against the incumbent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RatchetVerdict {
    /// Candidate satisfies all safety/UI guardrails and beats incumbent by `>= 50 bps`.
    Promote,
    /// Candidate satisfies all guardrails without regressing, but stays inside the `50 bps` deadband.
    HoldIncumbent,
    /// Candidate violates one or more guardrails or regresses past the `50 bps` deadband.
    Reject,
}

impl RatchetVerdict {
    /// Returns the canonical wire string (`O(1)`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Promote => "promote",
            Self::HoldIncumbent => "hold_incumbent",
            Self::Reject => "reject",
        }
    }

    pub(crate) const fn digest_tag(self) -> u8 {
        match self {
            Self::Promote => 1,
            Self::HoldIncumbent => 2,
            Self::Reject => 3,
        }
    }
}

impl fmt::Display for RatchetVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Two-tier `50 bps` deadband classification for a single lower-is-better metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricRatchetTier {
    /// Candidate strictly improved by `>= 50 bps`.
    Improved,
    /// Candidate stayed within `[-50 bps, +50 bps)` of incumbent.
    DeadbandNeutral,
    /// Candidate regressed strictly past `50 bps` worse than incumbent.
    Regressed,
}

impl MetricRatchetTier {
    /// Returns the canonical wire string (`O(1)`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Improved => "improved",
            Self::DeadbandNeutral => "deadband_neutral",
            Self::Regressed => "regressed",
        }
    }

    pub(crate) const fn digest_tag(self) -> u8 {
        match self {
            Self::Improved => 1,
            Self::DeadbandNeutral => 2,
            Self::Regressed => 3,
        }
    }
}

/// Candidate `MoE E_ext` cloud escalation postures evaluated via Pareto ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscalationPostureKind {
    /// Two-band hysteresis gate (`0 < tau_low <= tau_high < 1`).
    TwoBandHysteresis,
    /// Interactive user confirmation before cloud escalation.
    ConfirmEscalate,
    /// Automatic escalation above threshold.
    AutoEscalate,
}

impl EscalationPostureKind {
    /// Returns the canonical wire string (`O(1)`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TwoBandHysteresis => "two_band_hysteresis",
            Self::ConfirmEscalate => "confirm_escalate",
            Self::AutoEscalate => "auto_escalate",
        }
    }

    pub(crate) const fn digest_tag(self) -> u8 {
        match self {
            Self::TwoBandHysteresis => 1,
            Self::ConfirmEscalate => 2,
            Self::AutoEscalate => 3,
        }
    }
}

impl fmt::Display for EscalationPostureKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EscalationPostureKind {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto_escalate" => Ok(Self::AutoEscalate),
            "confirm_escalate" => Ok(Self::ConfirmEscalate),
            "two_band_hysteresis" => Ok(Self::TwoBandHysteresis),
            _ => Err(
                "unsupported escalation posture (expected \"auto_escalate\", \"confirm_escalate\", or \"two_band_hysteresis\")",
            ),
        }
    }
}

/// Fail-closed error returned by Moiric ratchet decoding and evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoiricRatchetError {
    /// Lexical, structural, or type-safety JSON rejection (maps to CLI exit code `2`).
    InvalidJson { code: &'static str, message: String },
    /// Unpinned power, invalid metric domain, or posture invariant failure (maps to CLI exit code `3`).
    DomainBound { code: &'static str, message: String },
    /// Checked integer arithmetic overflow (maps to CLI exit code `3`).
    ArithmeticOverflow { code: &'static str, message: String },
}

impl MoiricRatchetError {
    pub(crate) fn invalid_json(code: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidJson {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn domain(code: &'static str, message: impl Into<String>) -> Self {
        Self::DomainBound {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn overflow(message: impl Into<String>) -> Self {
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

    /// Returns `true` when this error reflects invalid/hostile JSON syntax or typing (`O(1)`).
    #[must_use]
    pub const fn is_json_syntax_error(&self) -> bool {
        matches!(self, Self::InvalidJson { .. })
    }
}

impl fmt::Display for MoiricRatchetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code(), self.message())
    }
}

impl std::error::Error for MoiricRatchetError {}

/// Lossless integer telemetry snapshot for either incumbent or candidate artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatchetSnapshot {
    pub ns_per_tok: u64,
    pub dual_rail_uj_per_task: u64,
    pub eval_nll_micro_nats: u64,
    pub vram_free_serving_mib: u64,
    pub vram_idle_parked_mib: u64,
    pub ui_frame_p99_us: u64,
    pub sse_p95_over_p50_bps: u32,
}

/// Lossless measured telemetry for one empirical `MoE E_ext` escalation posture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EscalationPostureSample {
    pub posture: EscalationPostureKind,
    pub verified_pass_bps: u32,
    pub mean_dual_rail_uj: u64,
    pub mean_cloud_nusd: u64,
    pub mean_wall_us: u64,
    pub false_escalation_bps: u32,
}

/// Complete input payload for Moiric promotion ratchet & escalation Pareto evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoiricRatchetRequest {
    pub unpinned_power_verified: bool,
    pub incumbent: RatchetSnapshot,
    pub candidate: RatchetSnapshot,
    pub postures: Vec<EscalationPostureSample>,
}

/// Per-metric two-tier `50 bps` deadband evaluation delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricRatchetDelta {
    pub incumbent: u64,
    pub candidate: u64,
    pub improvement_bps: i64,
    pub tier: MetricRatchetTier,
}

/// Deterministic Pareto rank entry for one measured escalation posture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscalationPostureRank {
    pub posture: EscalationPostureKind,
    pub pareto_rank: u32,
    pub pareto_optimal: bool,
    pub dominated_by: Vec<EscalationPostureKind>,
    pub dominates: Vec<EscalationPostureKind>,
    pub verified_pass_bps: u32,
    pub mean_dual_rail_uj: u64,
    pub mean_cloud_nusd: u64,
    pub mean_wall_us: u64,
    pub false_escalation_bps: u32,
}

/// Deterministic Pareto ranking report across empirical `MoE E_ext` escalation postures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscalationParetoReport {
    pub winning_posture: EscalationPostureKind,
    pub pareto_frontier: Vec<EscalationPostureKind>,
    pub ranked_postures: Vec<EscalationPostureRank>,
}

/// Complete canonical promotion ratchet, UI responsiveness, and Pareto report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoiricRatchetReport {
    pub verdict: RatchetVerdict,
    pub deadband_bps: u32,
    pub unpinned_power_verified: bool,
    pub ns_per_tok: MetricRatchetDelta,
    pub dual_rail_uj_per_task: MetricRatchetDelta,
    pub ui_frame_p99_us: MetricRatchetDelta,
    pub sse_p95_over_p50_bps: MetricRatchetDelta,
    pub eval_nll_delta_micro_nats: i64,
    pub vram_free_serving_mib: u64,
    pub vram_idle_parked_mib: u64,
    pub ui_responsive: bool,
    pub rejection_reasons: Vec<String>,
    pub escalation_pareto: EscalationParetoReport,
    pub report_sha256: String,
}
