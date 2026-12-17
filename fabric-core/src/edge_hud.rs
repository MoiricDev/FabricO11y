//! Sans-I/O 3-pipe edge appliance HUD session projector (`edge-hud-session-projector`).
//!
//! Strictly decodes lossless `u64`/`u32` JSON session telemetry for active (`serving`)
//! or parked (`idle_parked`) edge appliances, enforces fail-closed VRAM reserve,
//! zero-VRAM park, dual-rail turn energy, and speculative draft acceptance invariants,
//! and emits canonical JSON-ready projections alongside deterministic multi-line HUD
//! text and SHA-256 digests with zero floats, zero `unsafe`, and zero ambient I/O.

use fabric_evidence::sha256_bytes;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

/// Maximum accepted JSON payload size for bounded edge HUD projection (`64 KiB`).
pub const MAX_EDGE_HUD_INPUT_BYTES: usize = 65_536;
/// Minimum required free VRAM reserve while `appliance_state == "serving"` (`256 MiB`).
pub const MIN_SERVING_VRAM_RESERVE_MIB: u64 = 256;
/// Minimum accepted draft token rate while `appliance_state == "serving"` (`1.000000 = 1_000_000`).
pub const MIN_SERVING_DRAFT_TAU_MICRO: u64 = 1_000_000;
/// Fixed-point denominator for `draft_accepted_tau_micro` (`1.0 = 1_000_000`).
const TAU_MICRO_SCALE: u64 = 1_000_000;

/// Active or parked lifecycle state of a 3-pipe edge inference appliance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplianceState {
    /// Actively serving inference turns with live T0 VRAM and dual-rail silicon energy.
    Serving,
    /// Parked idle with GPU worker released and exact `0 MiB` retained T0 VRAM.
    IdleParked,
}

impl ApplianceState {
    /// Returns the canonical wire string (`O(1)`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Serving => "serving",
            Self::IdleParked => "idle_parked",
        }
    }

    const fn digest_tag(self) -> u8 {
        match self {
            Self::Serving => 1,
            Self::IdleParked => 2,
        }
    }
}

impl fmt::Display for ApplianceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ApplianceState {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "serving" => Ok(Self::Serving),
            "idle_parked" => Ok(Self::IdleParked),
            _ => Err("unsupported appliance_state (expected \"serving\" or \"idle_parked\")"),
        }
    }
}

/// Network bind scope of the edge appliance serving listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshBindScope {
    /// Local host loopback only (`127.0.0.0/8` or `::1`).
    Loopback,
    /// Authenticated private encrypted mesh interface.
    AuthenticatedMesh,
}

impl MeshBindScope {
    /// Returns the canonical wire string (`O(1)`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Loopback => "loopback",
            Self::AuthenticatedMesh => "authenticated_mesh",
        }
    }

    const fn digest_tag(self) -> u8 {
        match self {
            Self::Loopback => 1,
            Self::AuthenticatedMesh => 2,
        }
    }
}

impl fmt::Display for MeshBindScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MeshBindScope {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "loopback" => Ok(Self::Loopback),
            "authenticated_mesh" => Ok(Self::AuthenticatedMesh),
            _ => {
                Err("unsupported mesh_bind_scope (expected \"loopback\" or \"authenticated_mesh\")")
            }
        }
    }
}

/// Fail-closed error returned by edge HUD JSON decoding and invariant projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EdgeHudError {
    /// Lexical, structural, or type-safety JSON rejection (maps to CLI exit code `2`).
    InvalidJson { code: &'static str, message: String },
    /// Live power, VRAM reserve, idle park, or draft acceptance violation (maps to CLI exit code `3`).
    DomainBound { code: &'static str, message: String },
    /// Checked integer arithmetic overflow (maps to CLI exit code `3`).
    ArithmeticOverflow { code: &'static str, message: String },
}

impl EdgeHudError {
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

    /// Returns `true` when this error reflects invalid/hostile JSON syntax or typing (`O(1)`).
    #[must_use]
    pub const fn is_json_syntax_error(&self) -> bool {
        matches!(self, Self::InvalidJson { .. })
    }
}

impl fmt::Display for EdgeHudError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code(), self.message())
    }
}

impl std::error::Error for EdgeHudError {}

/// Lossless session telemetry snapshot emitted by a 3-pipe edge appliance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeHudSessionTelemetry {
    pub appliance_state: ApplianceState,
    pub t0_vram_used_mib: u64,
    pub t0_vram_total_mib: u64,
    pub t1_ram_used_mib: u64,
    pub t2_nvme_cold_fetches: u64,
    pub t2_queue_slack_skipped: u64,
    pub draft_accepted_tau_micro: u64,
    pub active_capsule_epoch: u64,
    pub ttft_us: u64,
    pub inter_burst_p50_us: u64,
    pub gpu_nvml_mw: u32,
    pub cpu_rapl_mw: u32,
    pub turn_gpu_nvml_uj: u64,
    pub turn_cpu_rapl_uj: u64,
    pub mesh_bind_scope: MeshBindScope,
}

/// Verified canonical edge HUD projection with deterministic HUD lines and SHA-256 digests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeHudProjection {
    pub appliance_state: ApplianceState,
    pub mesh_bind_scope: MeshBindScope,
    pub active_capsule_epoch: u64,
    pub t0_vram_used_mib: u64,
    pub t0_vram_total_mib: u64,
    pub t0_vram_free_mib: u64,
    pub t1_ram_used_mib: u64,
    pub t2_nvme_cold_fetches: u64,
    pub t2_queue_slack_skipped: u64,
    pub t2_slack_skip_bps: u32,
    pub draft_accepted_tau_micro: u64,
    pub ttft_us: u64,
    pub inter_burst_p50_us: u64,
    pub gpu_nvml_mw: u32,
    pub cpu_rapl_mw: u32,
    pub total_power_mw: u64,
    pub turn_gpu_nvml_uj: u64,
    pub turn_cpu_rapl_uj: u64,
    pub turn_total_energy_uj: u64,
    pub dual_rail_energy_verified: bool,
    pub vram_reserve_verified: bool,
    pub hud_lines: Vec<String>,
    pub projection_sha256: String,
    pub hud_text_sha256: String,
}

impl EdgeHudProjection {
    /// Renders the exact newline-terminated HUD text whose UTF-8 byte digest equals
    /// `self.hud_text_sha256` (`O(1)` over fixed 6 lines).
    #[must_use]
    pub fn hud_text(&self) -> String {
        let mut out = self.hud_lines.join("\n");
        out.push('\n');
        out
    }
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

fn compute_slack_skip_bps(cold_fetches: u64, slack_skipped: u64) -> u32 {
    let total = u128::from(cold_fetches) + u128::from(slack_skipped);
    if total == 0 {
        return 0;
    }
    let numerator = u128::from(slack_skipped) * 10_000 + (total / 2);
    (numerator / total) as u32
}

#[allow(clippy::too_many_arguments)]
fn hash_projection(
    telemetry: &EdgeHudSessionTelemetry,
    t0_vram_free_mib: u64,
    t2_slack_skip_bps: u32,
    total_power_mw: u64,
    turn_total_energy_uj: u64,
    dual_rail_energy_verified: bool,
    vram_reserve_verified: bool,
) -> String {
    let mut buf = Vec::with_capacity(160);
    buf.extend_from_slice(b"FABRIC_EDGE_HUD_SESSION_V1\0");
    buf.push(telemetry.appliance_state.digest_tag());
    buf.push(telemetry.mesh_bind_scope.digest_tag());
    buf.extend_from_slice(&telemetry.active_capsule_epoch.to_le_bytes());
    buf.extend_from_slice(&telemetry.t0_vram_used_mib.to_le_bytes());
    buf.extend_from_slice(&telemetry.t0_vram_total_mib.to_le_bytes());
    buf.extend_from_slice(&t0_vram_free_mib.to_le_bytes());
    buf.extend_from_slice(&telemetry.t1_ram_used_mib.to_le_bytes());
    buf.extend_from_slice(&telemetry.t2_nvme_cold_fetches.to_le_bytes());
    buf.extend_from_slice(&telemetry.t2_queue_slack_skipped.to_le_bytes());
    buf.extend_from_slice(&t2_slack_skip_bps.to_le_bytes());
    buf.extend_from_slice(&telemetry.draft_accepted_tau_micro.to_le_bytes());
    buf.extend_from_slice(&telemetry.ttft_us.to_le_bytes());
    buf.extend_from_slice(&telemetry.inter_burst_p50_us.to_le_bytes());
    buf.extend_from_slice(&telemetry.gpu_nvml_mw.to_le_bytes());
    buf.extend_from_slice(&telemetry.cpu_rapl_mw.to_le_bytes());
    buf.extend_from_slice(&total_power_mw.to_le_bytes());
    buf.extend_from_slice(&telemetry.turn_gpu_nvml_uj.to_le_bytes());
    buf.extend_from_slice(&telemetry.turn_cpu_rapl_uj.to_le_bytes());
    buf.extend_from_slice(&turn_total_energy_uj.to_le_bytes());
    buf.push(u8::from(dual_rail_energy_verified));
    buf.push(u8::from(vram_reserve_verified));
    hex_encode_32(&sha256_bytes(&buf))
}

/// Validates live power, VRAM reserve, idle park, and speculative draft acceptance invariants
/// and projects deterministic HUD output with SHA-256 digests.
///
/// Complexity: `O(1)` time and `O(1)` auxiliary space.
pub fn project_edge_hud_session(
    telemetry: &EdgeHudSessionTelemetry,
) -> Result<EdgeHudProjection, EdgeHudError> {
    let t0_vram_free_mib = telemetry
        .t0_vram_total_mib
        .checked_sub(telemetry.t0_vram_used_mib)
        .ok_or_else(|| {
            EdgeHudError::domain(
                "vram_used_exceeds_total",
                format!(
                    "t0_vram_used_mib ({}) exceeds t0_vram_total_mib ({})",
                    telemetry.t0_vram_used_mib, telemetry.t0_vram_total_mib
                ),
            )
        })?;

    match telemetry.appliance_state {
        ApplianceState::IdleParked => {
            if telemetry.t0_vram_used_mib != 0 {
                return Err(EdgeHudError::domain(
                    "idle_parked_vram_nonzero",
                    format!(
                        "appliance_state=idle_parked requires t0_vram_used_mib == 0 (got {} MiB)",
                        telemetry.t0_vram_used_mib
                    ),
                ));
            }
        }
        ApplianceState::Serving => {
            if t0_vram_free_mib < MIN_SERVING_VRAM_RESERVE_MIB {
                return Err(EdgeHudError::domain(
                    "vram_reserve_below_floor",
                    format!(
                        "appliance_state=serving requires >= {} MiB free T0 VRAM reserve (got {} MiB)",
                        MIN_SERVING_VRAM_RESERVE_MIB, t0_vram_free_mib
                    ),
                ));
            }
            if telemetry.turn_gpu_nvml_uj == 0 || telemetry.turn_cpu_rapl_uj == 0 {
                return Err(EdgeHudError::domain(
                    "serving_zero_dual_rail_energy",
                    format!(
                        "appliance_state=serving requires turn_gpu_nvml_uj > 0 && turn_cpu_rapl_uj > 0 (got gpu={}, cpu={})",
                        telemetry.turn_gpu_nvml_uj, telemetry.turn_cpu_rapl_uj
                    ),
                ));
            }
            if telemetry.draft_accepted_tau_micro < MIN_SERVING_DRAFT_TAU_MICRO {
                return Err(EdgeHudError::domain(
                    "draft_tau_below_unity",
                    format!(
                        "appliance_state=serving requires draft_accepted_tau_micro >= {} (got {})",
                        MIN_SERVING_DRAFT_TAU_MICRO, telemetry.draft_accepted_tau_micro
                    ),
                ));
            }
        }
    }

    let total_power_mw = u64::from(telemetry.gpu_nvml_mw) + u64::from(telemetry.cpu_rapl_mw);
    let turn_total_energy_uj = telemetry
        .turn_gpu_nvml_uj
        .checked_add(telemetry.turn_cpu_rapl_uj)
        .ok_or_else(|| {
            EdgeHudError::overflow("turn_gpu_nvml_uj + turn_cpu_rapl_uj overflows u64")
        })?;
    let t2_slack_skip_bps = compute_slack_skip_bps(
        telemetry.t2_nvme_cold_fetches,
        telemetry.t2_queue_slack_skipped,
    );
    let dual_rail_energy_verified =
        telemetry.turn_gpu_nvml_uj > 0 && telemetry.turn_cpu_rapl_uj > 0;
    let vram_reserve_verified = t0_vram_free_mib >= MIN_SERVING_VRAM_RESERVE_MIB;

    let projection_sha256 = hash_projection(
        telemetry,
        t0_vram_free_mib,
        t2_slack_skip_bps,
        total_power_mw,
        turn_total_energy_uj,
        dual_rail_energy_verified,
        vram_reserve_verified,
    );

    let vram_tag = match telemetry.appliance_state {
        ApplianceState::Serving => "reserve_256mib=ok",
        ApplianceState::IdleParked => "parked_zero_vram=ok",
    };
    let tau_whole = telemetry.draft_accepted_tau_micro / TAU_MICRO_SCALE;
    let tau_frac = telemetry.draft_accepted_tau_micro % TAU_MICRO_SCALE;

    let hud_lines = vec![
        format!(
            "EDGE HUD | state={} | scope={} | epoch={}",
            telemetry.appliance_state.as_str(),
            telemetry.mesh_bind_scope.as_str(),
            telemetry.active_capsule_epoch
        ),
        format!(
            "T0 VRAM  | used={} MiB | free={} MiB | total={} MiB | {}",
            telemetry.t0_vram_used_mib, t0_vram_free_mib, telemetry.t0_vram_total_mib, vram_tag
        ),
        format!(
            "T1/T2    | t1_ram={} MiB | t2_cold={} | t2_slack_skip={} ({} bps)",
            telemetry.t1_ram_used_mib,
            telemetry.t2_nvme_cold_fetches,
            telemetry.t2_queue_slack_skipped,
            t2_slack_skip_bps
        ),
        format!(
            "DECODE   | tau={tau_whole}.{tau_frac:06} | ttft_us={} | burst_p50_us={}",
            telemetry.ttft_us, telemetry.inter_burst_p50_us
        ),
        format!(
            "POWER    | gpu={} mW | cpu={} mW | total={} mW | turn_uj=gpu:{}+cpu:{}={}",
            telemetry.gpu_nvml_mw,
            telemetry.cpu_rapl_mw,
            total_power_mw,
            telemetry.turn_gpu_nvml_uj,
            telemetry.turn_cpu_rapl_uj,
            turn_total_energy_uj
        ),
        format!("SHA256   | {projection_sha256}"),
    ];

    let mut hud_text = hud_lines.join("\n");
    hud_text.push('\n');
    let hud_text_sha256 = hex_encode_32(&sha256_bytes(hud_text.as_bytes()));

    Ok(EdgeHudProjection {
        appliance_state: telemetry.appliance_state,
        mesh_bind_scope: telemetry.mesh_bind_scope,
        active_capsule_epoch: telemetry.active_capsule_epoch,
        t0_vram_used_mib: telemetry.t0_vram_used_mib,
        t0_vram_total_mib: telemetry.t0_vram_total_mib,
        t0_vram_free_mib,
        t1_ram_used_mib: telemetry.t1_ram_used_mib,
        t2_nvme_cold_fetches: telemetry.t2_nvme_cold_fetches,
        t2_queue_slack_skipped: telemetry.t2_queue_slack_skipped,
        t2_slack_skip_bps,
        draft_accepted_tau_micro: telemetry.draft_accepted_tau_micro,
        ttft_us: telemetry.ttft_us,
        inter_burst_p50_us: telemetry.inter_burst_p50_us,
        gpu_nvml_mw: telemetry.gpu_nvml_mw,
        cpu_rapl_mw: telemetry.cpu_rapl_mw,
        total_power_mw,
        turn_gpu_nvml_uj: telemetry.turn_gpu_nvml_uj,
        turn_cpu_rapl_uj: telemetry.turn_cpu_rapl_uj,
        turn_total_energy_uj,
        dual_rail_energy_verified,
        vram_reserve_verified,
        hud_lines,
        projection_sha256,
        hud_text_sha256,
    })
}

struct StrictJsonObjectParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> StrictJsonObjectParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn ws(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.bytes.get(self.pos).copied()
    }

    fn take(&mut self, expected: u8) -> bool {
        self.ws();
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_string(&mut self, context: &str) -> Result<String, EdgeHudError> {
        self.ws();
        if self.bytes.get(self.pos) != Some(&b'"') {
            if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
                return Err(EdgeHudError::invalid_json(
                    "null_value",
                    format!("{context} must not be null"),
                ));
            }
            return Err(EdgeHudError::invalid_json(
                "invalid_string",
                format!("expected JSON string for {context}"),
            ));
        }
        let start = self.pos;
        self.pos += 1;
        let mut escaped = false;
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                return serde_json::from_slice::<String>(&self.bytes[start..self.pos]).map_err(
                    |e| {
                        EdgeHudError::invalid_json(
                            "invalid_string",
                            format!("malformed JSON string for {context}: {e}"),
                        )
                    },
                );
            }
        }
        Err(EdgeHudError::invalid_json(
            "unterminated_string",
            format!("unterminated JSON string for {context}"),
        ))
    }

    fn parse_u64(&mut self, field: &str) -> Result<u64, EdgeHudError> {
        self.ws();
        if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
            return Err(EdgeHudError::invalid_json(
                "null_value",
                format!("{field} must not be null"),
            ));
        }
        let start = self.pos;
        match self.bytes.get(self.pos).copied() {
            Some(b'-') => {
                return Err(EdgeHudError::invalid_json(
                    "invalid_integer",
                    format!(
                        "{field} must be a canonical non-negative integer (negative values and -0 are rejected)"
                    ),
                ));
            }
            Some(b'0'..=b'9') => {}
            _ => {
                return Err(EdgeHudError::invalid_json(
                    "invalid_integer",
                    format!("{field} must be an unsigned JSON integer"),
                ));
            }
        }
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        // Reject fractional parts, exponents, or attached junk tokens immediately.
        if let Some(&next) = self.bytes.get(self.pos)
            && !matches!(next, b' ' | b'\n' | b'\r' | b'\t' | b',' | b'}')
        {
            return Err(EdgeHudError::invalid_json(
                "invalid_integer",
                format!(
                    "{field} must be a lossless base-10 unsigned integer (floats and exponents are rejected)"
                ),
            ));
        }
        let digits = &self.bytes[start..self.pos];
        if digits.len() > 1 && digits[0] == b'0' {
            return Err(EdgeHudError::invalid_json(
                "invalid_integer",
                format!("{field} has invalid leading zero"),
            ));
        }
        let raw = std::str::from_utf8(digits).map_err(|_| {
            EdgeHudError::invalid_json("invalid_integer", format!("{field} is not ASCII digits"))
        })?;
        raw.parse::<u64>().map_err(|_| {
            EdgeHudError::invalid_json(
                "integer_out_of_range",
                format!("{field} overflows lossless u64"),
            )
        })
    }

    fn parse_u32(&mut self, field: &str) -> Result<u32, EdgeHudError> {
        let val = self.parse_u64(field)?;
        u32::try_from(val).map_err(|_| {
            EdgeHudError::invalid_json("integer_out_of_range", format!("{field} overflows u32"))
        })
    }
}

fn require_field<T>(value: Option<T>, name: &str) -> Result<T, EdgeHudError> {
    value.ok_or_else(|| {
        EdgeHudError::invalid_json("missing_field", format!("missing required field `{name}`"))
    })
}

/// Strictly decodes a bounded JSON object into lossless [`EdgeHudSessionTelemetry`].
///
/// Rejects oversized input (`> 64 KiB`), invalid UTF-8, `null`, `-0`/`-0.0`/`-1e-400`,
/// floats, exponents, leading zeros, integer overflow, unknown keys, duplicate keys
/// (including Unicode-escaped duplicates), missing keys, and trailing tokens.
///
/// Complexity: `O(N)` time and space in `raw.len()` (`<= 64 KiB`).
pub fn decode_edge_hud_session_json(raw: &[u8]) -> Result<EdgeHudSessionTelemetry, EdgeHudError> {
    if raw.len() > MAX_EDGE_HUD_INPUT_BYTES {
        return Err(EdgeHudError::invalid_json(
            "input_too_large",
            format!(
                "input length {} exceeds maximum {} bytes",
                raw.len(),
                MAX_EDGE_HUD_INPUT_BYTES
            ),
        ));
    }
    let text = std::str::from_utf8(raw)
        .map_err(|e| EdgeHudError::invalid_json("invalid_utf8", format!("invalid UTF-8: {e}")))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(EdgeHudError::invalid_json(
            "empty_input",
            "empty JSON payload",
        ));
    }

    let mut parser = StrictJsonObjectParser::new(trimmed);
    if !parser.take(b'{') {
        return Err(EdgeHudError::invalid_json(
            "expected_json_object",
            "expected top-level JSON object for edge HUD session telemetry",
        ));
    }

    let mut seen_keys = BTreeSet::new();
    let mut appliance_state: Option<ApplianceState> = None;
    let mut t0_vram_used_mib: Option<u64> = None;
    let mut t0_vram_total_mib: Option<u64> = None;
    let mut t1_ram_used_mib: Option<u64> = None;
    let mut t2_nvme_cold_fetches: Option<u64> = None;
    let mut t2_queue_slack_skipped: Option<u64> = None;
    let mut draft_accepted_tau_micro: Option<u64> = None;
    let mut active_capsule_epoch: Option<u64> = None;
    let mut ttft_us: Option<u64> = None;
    let mut inter_burst_p50_us: Option<u64> = None;
    let mut gpu_nvml_mw: Option<u32> = None;
    let mut cpu_rapl_mw: Option<u32> = None;
    let mut turn_gpu_nvml_uj: Option<u64> = None;
    let mut turn_cpu_rapl_uj: Option<u64> = None;
    let mut mesh_bind_scope: Option<MeshBindScope> = None;

    if !parser.take(b'}') {
        loop {
            let key = parser.parse_string("object key")?;
            if !seen_keys.insert(key.clone()) {
                return Err(EdgeHudError::invalid_json(
                    "duplicate_key",
                    format!("duplicate JSON key `{key}`"),
                ));
            }
            if !parser.take(b':') {
                return Err(EdgeHudError::invalid_json(
                    "invalid_json",
                    format!("expected ':' after key `{key}`"),
                ));
            }
            match key.as_str() {
                "appliance_state" => {
                    let s = parser.parse_string("appliance_state")?;
                    let parsed = s.parse::<ApplianceState>().map_err(|msg| {
                        EdgeHudError::invalid_json("invalid_appliance_state", msg)
                    })?;
                    appliance_state = Some(parsed);
                }
                "t0_vram_used_mib" => {
                    t0_vram_used_mib = Some(parser.parse_u64("t0_vram_used_mib")?)
                }
                "t0_vram_total_mib" => {
                    t0_vram_total_mib = Some(parser.parse_u64("t0_vram_total_mib")?);
                }
                "t1_ram_used_mib" => t1_ram_used_mib = Some(parser.parse_u64("t1_ram_used_mib")?),
                "t2_nvme_cold_fetches" => {
                    t2_nvme_cold_fetches = Some(parser.parse_u64("t2_nvme_cold_fetches")?);
                }
                "t2_queue_slack_skipped" => {
                    t2_queue_slack_skipped = Some(parser.parse_u64("t2_queue_slack_skipped")?);
                }
                "draft_accepted_tau_micro" => {
                    draft_accepted_tau_micro = Some(parser.parse_u64("draft_accepted_tau_micro")?);
                }
                "active_capsule_epoch" => {
                    active_capsule_epoch = Some(parser.parse_u64("active_capsule_epoch")?);
                }
                "ttft_us" => ttft_us = Some(parser.parse_u64("ttft_us")?),
                "inter_burst_p50_us" => {
                    inter_burst_p50_us = Some(parser.parse_u64("inter_burst_p50_us")?);
                }
                "gpu_nvml_mw" => gpu_nvml_mw = Some(parser.parse_u32("gpu_nvml_mw")?),
                "cpu_rapl_mw" => cpu_rapl_mw = Some(parser.parse_u32("cpu_rapl_mw")?),
                "turn_gpu_nvml_uj" => {
                    turn_gpu_nvml_uj = Some(parser.parse_u64("turn_gpu_nvml_uj")?)
                }
                "turn_cpu_rapl_uj" => {
                    turn_cpu_rapl_uj = Some(parser.parse_u64("turn_cpu_rapl_uj")?)
                }
                "mesh_bind_scope" => {
                    let s = parser.parse_string("mesh_bind_scope")?;
                    let parsed = s.parse::<MeshBindScope>().map_err(|msg| {
                        EdgeHudError::invalid_json("invalid_mesh_bind_scope", msg)
                    })?;
                    mesh_bind_scope = Some(parsed);
                }
                unknown => {
                    return Err(EdgeHudError::invalid_json(
                        "unknown_field",
                        format!("unknown JSON field `{unknown}`"),
                    ));
                }
            }
            if parser.take(b'}') {
                break;
            }
            if !parser.take(b',') {
                return Err(EdgeHudError::invalid_json(
                    "invalid_json",
                    "expected ',' or '}' in JSON object",
                ));
            }
        }
    }

    if parser.peek().is_some() {
        return Err(EdgeHudError::invalid_json(
            "trailing_garbage",
            "unexpected trailing tokens after JSON object",
        ));
    }

    Ok(EdgeHudSessionTelemetry {
        appliance_state: require_field(appliance_state, "appliance_state")?,
        t0_vram_used_mib: require_field(t0_vram_used_mib, "t0_vram_used_mib")?,
        t0_vram_total_mib: require_field(t0_vram_total_mib, "t0_vram_total_mib")?,
        t1_ram_used_mib: require_field(t1_ram_used_mib, "t1_ram_used_mib")?,
        t2_nvme_cold_fetches: require_field(t2_nvme_cold_fetches, "t2_nvme_cold_fetches")?,
        t2_queue_slack_skipped: require_field(t2_queue_slack_skipped, "t2_queue_slack_skipped")?,
        draft_accepted_tau_micro: require_field(
            draft_accepted_tau_micro,
            "draft_accepted_tau_micro",
        )?,
        active_capsule_epoch: require_field(active_capsule_epoch, "active_capsule_epoch")?,
        ttft_us: require_field(ttft_us, "ttft_us")?,
        inter_burst_p50_us: require_field(inter_burst_p50_us, "inter_burst_p50_us")?,
        gpu_nvml_mw: require_field(gpu_nvml_mw, "gpu_nvml_mw")?,
        cpu_rapl_mw: require_field(cpu_rapl_mw, "cpu_rapl_mw")?,
        turn_gpu_nvml_uj: require_field(turn_gpu_nvml_uj, "turn_gpu_nvml_uj")?,
        turn_cpu_rapl_uj: require_field(turn_cpu_rapl_uj, "turn_cpu_rapl_uj")?,
        mesh_bind_scope: require_field(mesh_bind_scope, "mesh_bind_scope")?,
    })
}

/// Strictly decodes JSON session telemetry and runs fail-closed edge HUD projection.
///
/// Complexity: `O(N)` time and space in `raw.len()` (`<= 64 KiB`); `O(1)` projection arithmetic.
pub fn decode_and_project_edge_hud_json(raw: &[u8]) -> Result<EdgeHudProjection, EdgeHudError> {
    let telemetry = decode_edge_hud_session_json(raw)?;
    project_edge_hud_session(&telemetry)
}
