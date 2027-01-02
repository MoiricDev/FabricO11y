//! Domain types for Sans-I/O sovereign causal lineage across Nomos, Acumen, Imprint, and HexCore.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Normalized telemetry observation row fed into `build_sovereign_lineage`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SovereignObservation {
    pub timestamp_ms: i64,
    pub correlation_id: String,
    pub domain: String,
    pub host: Option<String>,
    pub slice: Option<String>,
    pub unit: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

/// Nomos host, slice, accelerator, and verification stage attributes for a correlation ID.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NomosStage {
    pub host: Option<String>,
    pub unit: Option<String>,
    pub slice: Option<String>,
    pub psi_memory_some_avg10: Option<f64>,
    pub accelerator_device: Option<String>,
    pub accelerator_clock_mhz: Option<f64>,
    pub verification_gate: Option<String>,
    pub verification_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silicon_phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_joules_per_token: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_joules_per_warrant: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_component: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_symptom: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_smid_or_core: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_accommodation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_quarantined_pages: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foundry_achieved_tflops: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foundry_hbm_bw_gbps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foundry_vram_active_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet_active_slots: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet_cu_burned: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_joules_per_verified_task: Option<f64>,
    pub observation_count: usize,
}

/// Acumen memory-tier, router dispersion, VSA cycle, and LoRA/D8 stage attributes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AcumenStage {
    pub t0_hits: Option<u64>,
    pub t1_hits: Option<u64>,
    pub t2_hits: Option<u64>,
    pub top32_entropy_unats: Option<i64>,
    pub router_dispersion_ppm: Option<u64>,
    pub vsa_cycle_q16: Option<i64>,
    pub lora_sha256: Option<String>,
    pub d8_hash: Option<String>,
    pub step_latency_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l2_persist_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastic_t0_fastpath_ratio_ppm: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_accept_len: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quest_kv_ratio_ppm: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_rtt_us: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_toploc_verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_fallback_t2_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engram_overlap_hidden_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engram_nvme_prefetch_us: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engram_page_cache_delta_bytes: Option<u64>,
    pub observation_count: usize,
}

/// Imprint sleep-LoRA NLL upper bound and canary verdict stage attributes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImprintStage {
    pub delta_nll_ub_unats: Option<i64>,
    pub canary_verdict: Option<String>,
    pub lora_sha256: Option<String>,
    pub observation_count: usize,
}

/// HexCore warrant status, VoC action, and turn token outcome stage attributes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HexCoreStage {
    pub warrant_status: Option<String>,
    pub voc_action: Option<String>,
    pub turn_tokens: Option<u64>,
    pub execution_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_bps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_retries: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_overhead_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_path_within_budget: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_dims: Option<u64>,
    pub observation_count: usize,
}

/// Directed causal edge linking adjacent sovereign stages for one correlation ID.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SovereignCausalEdge {
    pub from_stage: String,
    pub to_stage: String,
    pub correlation_id: String,
    pub relation: String,
}

/// Joined causal chain for one `correlation_id` across Nomos, Acumen, Imprint, and HexCore.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SovereignLineageChain {
    pub correlation_id: String,
    pub first_timestamp_ms: i64,
    pub last_timestamp_ms: i64,
    pub observation_count: usize,
    pub nomos: NomosStage,
    pub acumen: AcumenStage,
    pub imprint: ImprintStage,
    pub hexcore: HexCoreStage,
    pub edges: Vec<SovereignCausalEdge>,
}

/// Aggregate Sans-I/O lineage report returned by `build_sovereign_lineage`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SovereignLineageReport {
    pub total_observations: usize,
    pub joined_correlations: usize,
    pub unlinked_observations: usize,
    pub chains: Vec<SovereignLineageChain>,
}
