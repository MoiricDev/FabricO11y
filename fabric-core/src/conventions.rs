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
pub const IMPRINT_LORA_SHA256: &str = "imprint.lora_sha256";

// Wave 9 Silicon, Energy, Acumen, Mesh, and Hardware Health conventions.
pub const SILICON_PHASE: &str = "silicon.phase";
pub const ENERGY_JOULES_PER_TOKEN: &str = "energy.joules_per_token";
pub const ENERGY_JOULES_PER_WARRANT: &str = "energy.joules_per_warrant";
pub const ENERGY_JOULES_PER_TOKEN_UJ: &str = "energy.joules_per_token_uj";
pub const ENERGY_JOULES_PER_WARRANT_UJ: &str = "energy.joules_per_warrant_uj";
pub const ACUMEN_L2_PERSIST_BYTES: &str = "acumen.l2_persist_bytes";
pub const ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM: &str = "acumen.elastic_t0_fastpath_ratio_ppm";
pub const ACUMEN_SPEC_ACCEPT_LEN: &str = "acumen.spec_accept_len";
pub const ACUMEN_QUEST_KV_RATIO_PPM: &str = "acumen.quest_kv_ratio_ppm";
pub const MESH_RTT_US: &str = "mesh.rtt_us";
pub const MESH_TOPLOC_VERDICT: &str = "mesh.toploc_verdict";
pub const MESH_FALLBACK_T2_COUNT: &str = "mesh.fallback_t2_count";
pub const HARDWARE_COMPONENT: &str = "hardware.component";
pub const HARDWARE_SYMPTOM: &str = "hardware.symptom";
pub const HARDWARE_SMID_OR_CORE: &str = "hardware.smid_or_core";
pub const HARDWARE_ACCOMMODATION: &str = "hardware.accommodation";
pub const HARDWARE_QUARANTINED_PAGES: &str = "hardware.quarantined_pages";

// Wave 10 Multi-Slot Colab Fleet Saturation, Engram Overlap, and Joules/Task conventions.
pub const FOUNDRY_ACHIEVED_TFLOPS: &str = "foundry.achieved_tflops";
pub const FOUNDRY_HBM_BW_GBPS: &str = "foundry.hbm_bw_gbps";
pub const FOUNDRY_VRAM_ACTIVE_BYTES: &str = "foundry.vram_active_bytes";
pub const FLEET_ACTIVE_SLOTS: &str = "fleet.active_slots";
pub const FLEET_CU_BURNED: &str = "fleet.cu_burned";
pub const ENGRAM_OVERLAP_HIDDEN_PCT: &str = "engram.overlap_hidden_pct";
pub const ENGRAM_NVME_PREFETCH_US: &str = "engram.nvme_prefetch_us";
pub const ENGRAM_PAGE_CACHE_DELTA_BYTES: &str = "engram.page_cache_delta_bytes";
pub const ENERGY_JOULES_PER_VERIFIED_TASK: &str = "energy.joules_per_verified_task";
pub const ENERGY_JOULES_PER_VERIFIED_TASK_UJ: &str = "energy.joules_per_verified_task_uj";

// Bounded AI/ML inference signals emitted by Acumen (Acumen ADR 0003).
pub const AI_INFERENCE_TTFT_MS: &str = "ai.inference.ttft_ms";
pub const AI_INFERENCE_TPOT_MS: &str = "ai.inference.tpot_ms";
pub const AI_INFERENCE_KV_CACHE_UTILIZATION: &str = "ai.inference.kv_cache_utilization";
pub const AI_INFERENCE_QUEUE_WAIT_MS: &str = "ai.inference.queue_wait_ms";

// Inference execution & HexCore fast-path telemetry conventions.
pub const INFERENCE_PROVIDER: &str = "inference.provider";
pub const INFERENCE_MODEL: &str = "inference.model";
pub const INFERENCE_SERVICE_TIER: &str = "inference.service_tier";
pub const INFERENCE_STOP_REASON: &str = "inference.stop_reason";
pub const INFERENCE_CACHE_HIT_BPS: &str = "inference.cache_hit_bps";
pub const INFERENCE_REASONING_SHARE_BPS: &str = "inference.reasoning_share_bps";
pub const INFERENCE_TTFT_MS: &str = "inference.ttft_ms";
pub const INFERENCE_STREAM_MS: &str = "inference.stream_ms";
pub const INFERENCE_CAPACITY_RETRIES: &str = "inference.capacity_retries";
pub const INFERENCE_EMBEDDING_DIMS: &str = "inference.embedding_dims";
pub const HEXCORE_TOTAL_OVERHEAD_US: &str = "hexcore.total_overhead_us";
pub const HEXCORE_FAST_PATH_WITHIN_BUDGET: &str = "hexcore.fast_path_within_budget";

pub const NUMERIC: &[&str] = &[
    "accelerator.clock_mhz",
    "acumen.t0_hits",
    "acumen.t1_hits",
    "acumen.t2_hits",
    "acumen.top32_entropy_unats",
    "acumen.router_dispersion_ppm",
    "acumen.vsa_cycle_q16",
    "acumen.l2_persist_bytes",
    "acumen.elastic_t0_fastpath_ratio_ppm",
    "acumen.spec_accept_len",
    "acumen.quest_kv_ratio_ppm",
    "energy.joules_per_token",
    "energy.joules_per_warrant",
    "energy.joules_per_token_uj",
    "energy.joules_per_warrant_uj",
    "energy.joules_per_verified_task",
    "energy.joules_per_verified_task_uj",
    "foundry.achieved_tflops",
    "foundry.hbm_bw_gbps",
    "foundry.vram_active_bytes",
    "fleet.active_slots",
    "fleet.cu_burned",
    "engram.overlap_hidden_pct",
    "engram.nvme_prefetch_us",
    "engram.page_cache_delta_bytes",
    "mesh.rtt_us",
    "mesh.fallback_t2_count",
    "hardware.quarantined_pages",
    "imprint.delta_nll_ub_unats",
    "execution.duration_ms",
    "execution.step_count",
    "tokens.total",
    "tokens.budget",
    "tokens.billed_input",
    "tokens.cached_read",
    "tokens.billed_output",
    "tokens.reasoning",
    "inference.cache_hit_bps",
    "inference.reasoning_share_bps",
    "inference.ttft_ms",
    "inference.stream_ms",
    "inference.capacity_retries",
    "inference.embedding_dims",
    "hexcore.total_overhead_us",
    "accelerator.dmem_peak_bytes",
    "accelerator.vram_used_bytes",
    "accelerator.vram_total_bytes",
    "accelerator.utilization_pct",
];
