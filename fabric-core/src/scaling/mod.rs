//! Deterministic Sans-I/O environment budget derivation and self-aware scaling calculus.
//!
//! All math uses integer/basis-point arithmetic (`0..=10_000` bps = `0.00%..=100.00%`)
//! with no floating point, filesystem, network, clock, or vendor-model dependencies.

mod calculus;

pub use calculus::{CalculusTracker, burn_rate_eta_secs, evaluate_snapshot, ratio_bps};
use serde::{Deserialize, Serialize};

pub(super) const KIB: u64 = 1024;
pub(super) const MIB: u64 = 1024 * 1024;
pub(super) const GIB: u64 = 1024 * 1024 * 1024;

const DEFAULT_MEMORY_BYTES: u64 = GIB;
const DEFAULT_CPU_MILLICORES: u32 = 2_000;

/// Coarse physical storage performance tier reported by the host probe.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum StorageTier {
    #[default]
    Unknown,
    RotationalOrStandardPd,
    SolidStateOrNvme,
}

impl StorageTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::RotationalOrStandardPd => "rotational_or_standard_pd",
            Self::SolidStateOrNvme => "solid_state_or_nvme",
        }
    }
}

/// ZSTD compression tier selected for projection Parquet segments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParquetCompressionProfile {
    ZstdFast,
    ZstdBalanced,
}

impl ParquetCompressionProfile {
    pub const fn zstd_level(self) -> i32 {
        match self {
            Self::ZstdFast => 1,
            Self::ZstdBalanced => 3,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ZstdFast => "zstd_fast",
            Self::ZstdBalanced => "zstd_balanced",
        }
    }
}

/// Host and cgroup physical ceilings observed at startup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEnvelope {
    pub cgroup_memory_limit_bytes: Option<u64>,
    pub host_memory_total_bytes: Option<u64>,
    pub effective_cpu_millicores: Option<u32>,
    pub storage_tier: StorageTier,
}

/// Runtime resource budgets derived deterministically from a [`HostEnvelope`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudget {
    pub effective_memory_bytes: u64,
    pub effective_cpu_millicores: u32,
    pub storage_tier: StorageTier,
    pub query_pool_bytes: usize,
    pub sqlite_cache_kib: u32,
    pub parquet_compression: ParquetCompressionProfile,
    pub parquet_row_group_rows: usize,
    pub projector_flush_interval_ms: u64,
    pub worker_threads: usize,
}

impl ResourceBudget {
    pub fn derive(envelope: &HostEnvelope) -> Self {
        let effective_memory_bytes = match (
            envelope.cgroup_memory_limit_bytes.filter(|&v| v > 0),
            envelope.host_memory_total_bytes.filter(|&v| v > 0),
        ) {
            (Some(cg), Some(host)) => cg.min(host),
            (Some(cg), None) => cg,
            (None, Some(host)) => host,
            (None, None) => DEFAULT_MEMORY_BYTES,
        };
        let effective_cpu_millicores = envelope
            .effective_cpu_millicores
            .filter(|&c| c > 0)
            .unwrap_or(DEFAULT_CPU_MILLICORES);
        let query_pool_u64 = (effective_memory_bytes / 4).clamp(32 * MIB, 4 * GIB);
        let query_pool_bytes = usize::try_from(query_pool_u64).unwrap_or((256 * MIB) as usize);
        let sqlite_cache_kib = ((effective_memory_bytes / 128) / KIB).clamp(512, 32_768) as u32;
        let parquet_compression =
            if effective_cpu_millicores >= 8_000 && effective_memory_bytes >= 8 * GIB {
                ParquetCompressionProfile::ZstdBalanced
            } else {
                ParquetCompressionProfile::ZstdFast
            };
        // Capped at MAX_APPLY_ROWS (8_192) so every derived row-group target is reachable.
        let parquet_row_group_rows = if effective_memory_bytes < GIB {
            2_048
        } else if effective_memory_bytes < 4 * GIB {
            4_096
        } else {
            8_192
        };
        let projector_flush_interval_ms = match envelope.storage_tier {
            StorageTier::RotationalOrStandardPd => 2_000,
            StorageTier::SolidStateOrNvme | StorageTier::Unknown => 1_000,
        };
        let whole_cpus = usize::try_from((effective_cpu_millicores / 1_000).max(1)).unwrap_or(1);
        let worker_threads = whole_cpus.saturating_mul(2).clamp(2, 16);
        Self {
            effective_memory_bytes,
            effective_cpu_millicores,
            storage_tier: envelope.storage_tier,
            query_pool_bytes,
            sqlite_cache_kib,
            parquet_compression,
            parquet_row_group_rows,
            projector_flush_interval_ms,
            worker_threads,
        }
    }

    pub fn format_log_line(&self) -> String {
        format!(
            "fabric-server: scaling-budget eff_mem_bytes={} eff_cpu_m={} storage_tier={} query_pool_bytes={} sqlite_cache_kib={} parquet_codec={} parquet_zstd_level={} parquet_row_group_rows={} projector_flush_interval_ms={} worker_threads={}",
            self.effective_memory_bytes,
            self.effective_cpu_millicores,
            self.storage_tier.as_str(),
            self.query_pool_bytes,
            self.sqlite_cache_kib,
            self.parquet_compression.as_str(),
            self.parquet_compression.zstd_level(),
            self.parquet_row_group_rows,
            self.projector_flush_interval_ms,
            self.worker_threads,
        )
    }
}

/// Live physical and storage measurements evaluated by the scaling calculus.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSample {
    pub memory_working_set_bytes: Option<u64>,
    pub memory_limit_bytes: Option<u64>,
    pub memory_spendable_bytes: Option<u64>,
    pub psi_mem_some_avg10_bps: u32,
    pub psi_mem_full_avg10_bps: u32,
    pub psi_io_some_avg10_bps: u32,
    pub psi_io_full_avg10_bps: u32,
    pub psi_cpu_some_avg10_bps: u32,
    #[serde(default)]
    pub cpu_steal_bps: Option<u32>,
    pub open_descriptors: Option<u64>,
    pub nofile_soft_limit: Option<u64>,
    pub canonical_used_bytes: Option<u64>,
    pub canonical_quota_bytes: u64,
    pub projection_used_bytes: Option<u64>,
    pub projection_quota_bytes: u64,
    pub projection_manifest_bytes: Option<u64>,
    pub projection_max_manifest_bytes: u64,
    pub projection_segment_count: Option<u64>,
    pub canonical_fs_total_bytes: Option<u64>,
    pub canonical_fs_avail_bytes: Option<u64>,
    pub projection_fs_total_bytes: Option<u64>,
    pub projection_fs_avail_bytes: Option<u64>,
    #[serde(default)]
    pub same_backing_fs: bool,
    pub projection_lag_rows: Option<u64>,
    pub active_connections: usize,
    pub connection_limit: usize,
    pub enrolled_origins: usize,
    pub storage_tier: StorageTier,
}

/// Severity rank for emitted scaling advisories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvisorySeverity {
    Warn,
    Critical,
}

impl AdvisorySeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warn => "warn",
            Self::Critical => "critical",
        }
    }
}

/// Specific physical bottleneck detected by the scaling calculus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalingIssue {
    MemoryCeilingPressure,
    DescriptorCeilingPressure,
    CpuThrottleOrSaturation,
    StorageIoBottleneck,
    CanonicalQuotaExhaustion,
    ProjectionQuotaExhaustion,
    ProjectionManifestCapApproaching,
    ProjectionSmallSegmentFragmentation,
    BackingVolumeLowFreeSpace,
    ProjectionBacklogLag,
    ConnectionPoolSaturation,
    MultiOriginFanInPressure,
    ColdHistoryBurstCandidate,
}

impl ScalingIssue {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MemoryCeilingPressure => "memory_ceiling_pressure",
            Self::DescriptorCeilingPressure => "descriptor_ceiling_pressure",
            Self::CpuThrottleOrSaturation => "cpu_throttle_or_saturation",
            Self::StorageIoBottleneck => "storage_io_bottleneck",
            Self::CanonicalQuotaExhaustion => "canonical_quota_exhaustion",
            Self::ProjectionQuotaExhaustion => "projection_quota_exhaustion",
            Self::ProjectionManifestCapApproaching => "projection_manifest_cap_approaching",
            Self::ProjectionSmallSegmentFragmentation => "projection_small_segment_fragmentation",
            Self::BackingVolumeLowFreeSpace => "backing_volume_low_free_space",
            Self::ProjectionBacklogLag => "projection_backlog_lag",
            Self::ConnectionPoolSaturation => "connection_pool_saturation",
            Self::MultiOriginFanInPressure => "multi_origin_fan_in_pressure",
            Self::ColdHistoryBurstCandidate => "cold_history_burst_candidate",
        }
    }

    pub(super) const fn immediate_on_critical(self) -> bool {
        matches!(
            self,
            Self::MemoryCeilingPressure
                | Self::DescriptorCeilingPressure
                | Self::CanonicalQuotaExhaustion
                | Self::ProjectionQuotaExhaustion
                | Self::ProjectionManifestCapApproaching
                | Self::BackingVolumeLowFreeSpace
        )
    }
}

/// Recommended vertical, storage, operational, or justified distributed measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalingMeasure {
    VerticalRam,
    VerticalCpu,
    StorageTierUpgrade,
    RaiseDescriptorLimit,
    ExpandQuotaOrEnableRollingTtl,
    CompactProjectionSegments,
    ExpandBackingVolume,
    RaiseConnectionLimit,
    EdgePushdownFederation,
    StatelessBurstOffload,
}

impl ScalingMeasure {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VerticalRam => "vertical_ram",
            Self::VerticalCpu => "vertical_cpu",
            Self::StorageTierUpgrade => "storage_tier_upgrade",
            Self::RaiseDescriptorLimit => "raise_descriptor_limit",
            Self::ExpandQuotaOrEnableRollingTtl => "expand_quota_or_enable_rolling_ttl",
            Self::CompactProjectionSegments => "compact_projection_segments",
            Self::ExpandBackingVolume => "expand_backing_volume",
            Self::RaiseConnectionLimit => "raise_connection_limit",
            Self::EdgePushdownFederation => "edge_pushdown_federation",
            Self::StatelessBurstOffload => "stateless_burst_offload",
        }
    }
}

/// Actionable scaling advisory pointing to one bottleneck and remedy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScalingAdvisory {
    pub severity: AdvisorySeverity,
    pub issue: ScalingIssue,
    pub measure: ScalingMeasure,
    pub metric_name: String,
    pub measured: u64,
    pub ceiling: u64,
    pub utilization_bps: u32,
    pub eta_seconds: Option<u64>,
    pub summary: String,
    pub recommendation: String,
}

impl ScalingAdvisory {
    pub fn format_log_line(&self) -> String {
        let pct_whole = self.utilization_bps / 100;
        let pct_frac = self.utilization_bps % 100;
        let eta = self
            .eta_seconds
            .map(|s| format!(" eta_s={s}"))
            .unwrap_or_default();
        format!(
            "fabric-server: scaling-calculus level={} issue={} measure={} metric={} measured={} ceiling={} util_pct={pct_whole}.{pct_frac:02}{eta} summary=\"{}\" recommend=\"{}\"",
            self.severity.as_str(),
            self.issue.as_str(),
            self.measure.as_str(),
            sanitize_log_token(&self.metric_name),
            self.measured,
            self.ceiling,
            escape_log_field(&self.summary),
            escape_log_field(&self.recommendation),
        )
    }
}

/// Transition emitted by [`CalculusTracker`] after hysteresis and cooldown checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalculusEvent {
    Advisory(ScalingAdvisory),
    Recovered {
        issue: ScalingIssue,
        summary: String,
    },
}

impl CalculusEvent {
    pub fn format_log_line(&self) -> String {
        match self {
            Self::Advisory(advisory) => advisory.format_log_line(),
            Self::Recovered { issue, summary } => format!(
                "fabric-server: scaling-calculus level=info issue={} state=recovered summary=\"{}\"",
                issue.as_str(),
                escape_log_field(summary),
            ),
        }
    }
}

/// Hysteresis and rate-limit policy for [`CalculusTracker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalculusConfig {
    pub transient_confirm_samples: u32,
    pub cooldown_secs: u64,
}

impl Default for CalculusConfig {
    fn default() -> Self {
        Self {
            transient_confirm_samples: 2,
            cooldown_secs: 300,
        }
    }
}

fn escape_log_field(raw: &str) -> String {
    let sanitized = crate::terminal::sanitize_terminal_text(raw);
    let mut out = String::with_capacity(sanitized.len());
    for ch in sanitized.chars() {
        match ch {
            '"' => out.push('\''),
            c => out.push(c),
        }
    }
    out
}

fn sanitize_log_token(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}
