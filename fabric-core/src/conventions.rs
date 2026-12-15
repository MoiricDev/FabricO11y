//! Sovereign observability attribute constants for telemetry filtering and attribution.

pub const CORRELATION_ID: &str = "correlation_id";
pub const ACCELERATOR_CLOCK_MHZ: &str = "accelerator.clock_mhz";
pub const ACUMEN_T0_HITS: &str = "acumen.t0_hits";
pub const ACUMEN_T1_HITS: &str = "acumen.t1_hits";
pub const ACUMEN_T2_HITS: &str = "acumen.t2_hits";
pub const ACUMEN_TOP32_ENTROPY_UNATS: &str = "acumen.top32_entropy_unats";
pub const ACUMEN_ROUTER_DISPERSION_PPM: &str = "acumen.router_dispersion_ppm";
pub const ACUMEN_VSA_CYCLE_Q16: &str = "acumen.vsa_cycle_q16";
pub const ACUMEN_LORA_SHA256: &str = "acumen.lora_sha256";
pub const ACUMEN_D8_HASH: &str = "acumen.d8_hash";
pub const HEXCORE_WARRANT_STATUS: &str = "hexcore.warrant_status";
pub const HEXCORE_VOC_ACTION: &str = "hexcore.voc_action";
pub const IMPRINT_DELTA_NLL_UB_UNATS: &str = "imprint.delta_nll_ub_unats";
pub const IMPRINT_CANARY_VERDICT: &str = "imprint.canary_verdict";

pub const NUMERIC: &[&str] = &[
    "accelerator.clock_mhz",
    "acumen.t0_hits",
    "acumen.t1_hits",
    "acumen.t2_hits",
    "acumen.top32_entropy_unats",
    "acumen.router_dispersion_ppm",
    "acumen.vsa_cycle_q16",
    "imprint.delta_nll_ub_unats",
    "execution.duration_ms",
    "execution.step_count",
    "tokens.total",
    "tokens.budget",
    "accelerator.dmem_peak_bytes",
    "accelerator.vram_used_bytes",
    "accelerator.vram_total_bytes",
    "accelerator.utilization_pct",
];
