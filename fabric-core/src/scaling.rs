//! Deterministic Sans-I/O environment budget derivation and self-aware scaling calculus.
//!
//! All math uses integer/basis-point arithmetic (`0..=10_000` bps = `0.00%..=100.00%`)
//! with no floating point, filesystem, network, clock, or vendor-model dependencies.

use admission_kernel::telemetry::elastic_spendable;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;

const DEFAULT_MEMORY_BYTES: u64 = GIB;
const DEFAULT_CPU_MILLICORES: u32 = 2_000;
const MAX_ETA_SECONDS: u64 = 30 * 86_400;
const BPS_SCALE: u128 = 10_000;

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
    pub canonical_fs_total_bytes: Option<u64>,
    pub canonical_fs_avail_bytes: Option<u64>,
    pub projection_fs_total_bytes: Option<u64>,
    pub projection_fs_avail_bytes: Option<u64>,
    pub storage_tier: StorageTier,
    pub nofile_soft_limit: Option<u64>,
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
    pub projector_quiet_ms: u64,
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
        let parquet_row_group_rows = if effective_memory_bytes < GIB {
            2_048
        } else if effective_memory_bytes < 4 * GIB {
            4_096
        } else if effective_memory_bytes < 16 * GIB {
            8_192
        } else {
            16_384
        };
        let projector_quiet_ms = match envelope.storage_tier {
            StorageTier::RotationalOrStandardPd => 500,
            StorageTier::SolidStateOrNvme | StorageTier::Unknown => 25,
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
            projector_quiet_ms,
            worker_threads,
        }
    }

    pub fn format_log_line(&self) -> String {
        format!(
            "fabric-server: scaling-budget eff_mem_bytes={} eff_cpu_m={} storage_tier={} query_pool_bytes={} sqlite_cache_kib={} parquet_codec={} parquet_zstd_level={} parquet_row_group_rows={} projector_quiet_ms={} worker_threads={}",
            self.effective_memory_bytes,
            self.effective_cpu_millicores,
            self.storage_tier.as_str(),
            self.query_pool_bytes,
            self.sqlite_cache_kib,
            self.parquet_compression.as_str(),
            self.parquet_compression.zstd_level(),
            self.parquet_row_group_rows,
            self.projector_quiet_ms,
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

    const fn immediate_on_critical(self) -> bool {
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
            escape_log_field(&self.metric_name),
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

#[derive(Clone, Copy, Debug, Default)]
struct IssueState {
    consecutive_breach: u32,
    consecutive_healthy: u32,
    active_severity: Option<AdvisorySeverity>,
    last_emit_secs: Option<u64>,
}

/// Stateful hysteresis, burn-rate ETA, cooldown, and recovery tracker.
#[derive(Clone, Debug)]
pub struct CalculusTracker {
    budget: ResourceBudget,
    config: CalculusConfig,
    prev_elapsed_secs: Option<u64>,
    prev_sample: Option<RuntimeSample>,
    issues: BTreeMap<ScalingIssue, IssueState>,
}

impl CalculusTracker {
    pub fn new(budget: ResourceBudget, config: CalculusConfig) -> Self {
        Self {
            budget,
            config: CalculusConfig {
                transient_confirm_samples: config.transient_confirm_samples.max(1),
                cooldown_secs: config.cooldown_secs,
            },
            prev_elapsed_secs: None,
            prev_sample: None,
            issues: BTreeMap::new(),
        }
    }

    pub fn observe(&mut self, sample: &RuntimeSample, elapsed_secs: u64) -> Vec<CalculusEvent> {
        let dt_secs = self
            .prev_elapsed_secs
            .filter(|&prev| elapsed_secs > prev)
            .map(|prev| elapsed_secs - prev)
            .unwrap_or(0);
        let advisories =
            evaluate_snapshot(&self.budget, self.prev_sample.as_ref(), sample, dt_secs);
        let mut by_issue: BTreeMap<ScalingIssue, ScalingAdvisory> = BTreeMap::new();
        for advisory in advisories {
            by_issue.insert(advisory.issue, advisory);
        }

        let mut events = Vec::new();
        let confirm_needed = self.config.transient_confirm_samples;

        for (issue, advisory) in &by_issue {
            let state = self.issues.entry(*issue).or_default();
            state.consecutive_breach = state.consecutive_breach.saturating_add(1);
            state.consecutive_healthy = 0;

            let required = if advisory.severity == AdvisorySeverity::Critical
                && issue.immediate_on_critical()
            {
                1
            } else {
                confirm_needed
            };
            if state.consecutive_breach < required {
                continue;
            }

            let escalated = matches!(
                (state.active_severity, advisory.severity),
                (Some(AdvisorySeverity::Warn), AdvisorySeverity::Critical)
            );
            let cooldown_elapsed = state.last_emit_secs.is_none_or(|last| {
                elapsed_secs >= last && elapsed_secs - last >= self.config.cooldown_secs
            });

            if state.active_severity.is_none() || escalated || cooldown_elapsed {
                state.active_severity = Some(advisory.severity);
                state.last_emit_secs = Some(elapsed_secs);
                events.push(CalculusEvent::Advisory(advisory.clone()));
            }
        }

        let tracked: Vec<ScalingIssue> = self.issues.keys().copied().collect();
        let mut remove_keys = Vec::new();
        for issue in tracked {
            if by_issue.contains_key(&issue) {
                continue;
            }
            let Some(state) = self.issues.get_mut(&issue) else {
                continue;
            };
            state.consecutive_breach = 0;
            state.consecutive_healthy = state.consecutive_healthy.saturating_add(1);
            if let Some(_prev_sev) = state.active_severity {
                if state.consecutive_healthy >= confirm_needed {
                    state.active_severity = None;
                    state.last_emit_secs = None;
                    events.push(CalculusEvent::Recovered {
                        issue,
                        summary: format!(
                            "{} returned below threshold for {} consecutive samples",
                            issue.as_str(),
                            state.consecutive_healthy
                        ),
                    });
                    remove_keys.push(issue);
                }
            } else {
                remove_keys.push(issue);
            }
        }
        for key in remove_keys {
            self.issues.remove(&key);
        }

        events.sort_by(|a, b| match (a, b) {
            (CalculusEvent::Advisory(x), CalculusEvent::Advisory(y)) => y
                .severity
                .cmp(&x.severity)
                .then_with(|| y.utilization_bps.cmp(&x.utilization_bps))
                .then_with(|| x.issue.cmp(&y.issue)),
            (CalculusEvent::Advisory(_), CalculusEvent::Recovered { .. }) => {
                std::cmp::Ordering::Less
            }
            (CalculusEvent::Recovered { .. }, CalculusEvent::Advisory(_)) => {
                std::cmp::Ordering::Greater
            }
            (
                CalculusEvent::Recovered { issue: x, .. },
                CalculusEvent::Recovered { issue: y, .. },
            ) => x.cmp(y),
        });

        self.prev_elapsed_secs = Some(elapsed_secs);
        self.prev_sample = Some(sample.clone());
        events
    }
}

/// Computes `floor(measured * 10_000 / ceiling)` using `u128`, returning `0` if `ceiling == 0`.
pub fn ratio_bps(measured: u64, ceiling: u64) -> u32 {
    if ceiling == 0 {
        return 0;
    }
    let raw = u128::from(measured).saturating_mul(BPS_SCALE) / u128::from(ceiling);
    u32::try_from(raw.min(u128::from(u32::MAX))).unwrap_or(u32::MAX)
}

/// Linear burn-rate ETA in seconds, bounded to 30 days. Returns `None` when not growing.
pub fn burn_rate_eta_secs(prev: Option<u64>, curr: u64, ceiling: u64, dt_secs: u64) -> Option<u64> {
    let prev = prev?;
    if dt_secs == 0 || curr <= prev || ceiling <= curr {
        return None;
    }
    let delta = u128::from(curr - prev);
    let remaining = u128::from(ceiling - curr);
    let eta = remaining.saturating_mul(u128::from(dt_secs)) / delta;
    let eta_u64 = u64::try_from(eta).ok()?;
    (eta_u64 <= MAX_ETA_SECONDS).then_some(eta_u64)
}

/// Pure single-snapshot evaluation of all scaling calculus rules.
pub fn evaluate_snapshot(
    budget: &ResourceBudget,
    prev: Option<&RuntimeSample>,
    sample: &RuntimeSample,
    dt_secs: u64,
) -> Vec<ScalingAdvisory> {
    let mut advisories = Vec::new();

    // 1. Memory ceiling pressure -> VerticalRam
    let mut memory_severity: Option<AdvisorySeverity> = None;
    let spendable_mem = sample
        .memory_spendable_bytes
        .or_else(|| sample.memory_limit_bytes.map(elastic_spendable));
    if let (Some(working_set), Some(spendable)) = (sample.memory_working_set_bytes, spendable_mem)
        && spendable > 0
    {
        let util = ratio_bps(working_set, spendable);
        let severity = if util >= 10_000 || sample.psi_mem_full_avg10_bps >= 200 {
            Some(AdvisorySeverity::Critical)
        } else if util >= 8_500 || sample.psi_mem_some_avg10_bps >= 500 {
            Some(AdvisorySeverity::Warn)
        } else {
            None
        };
        if let Some(sev) = severity {
            memory_severity = Some(sev);
            advisories.push(ScalingAdvisory {
                severity: sev,
                issue: ScalingIssue::MemoryCeilingPressure,
                measure: ScalingMeasure::VerticalRam,
                metric_name: "memory_working_set_bytes".into(),
                measured: working_set,
                ceiling: spendable,
                utilization_bps: util,
                eta_seconds: burn_rate_eta_secs(
                    prev.and_then(|p| p.memory_working_set_bytes),
                    working_set,
                    spendable,
                    dt_secs,
                ),
                summary: format!(
                    "working set {working_set} B against spendable ceiling {spendable} B (psi_mem_some_bps={}, psi_mem_full_bps={})",
                    sample.psi_mem_some_avg10_bps, sample.psi_mem_full_avg10_bps
                ),
                recommendation: "raise cgroup MemoryHigh/MemoryMax or move up a vertical RAM tier (for example e2-micro to e2-small or e2-medium)".into(),
            });
        }
    } else if sample.psi_mem_full_avg10_bps >= 200 || sample.psi_mem_some_avg10_bps >= 500 {
        let sev = if sample.psi_mem_full_avg10_bps >= 200 {
            AdvisorySeverity::Critical
        } else {
            AdvisorySeverity::Warn
        };
        memory_severity = Some(sev);
        let (metric, measured, ceiling) = if sample.psi_mem_full_avg10_bps >= 200 {
            (
                "psi_mem_full_avg10_bps",
                u64::from(sample.psi_mem_full_avg10_bps),
                200,
            )
        } else {
            (
                "psi_mem_some_avg10_bps",
                u64::from(sample.psi_mem_some_avg10_bps),
                500,
            )
        };
        advisories.push(ScalingAdvisory {
            severity: sev,
            issue: ScalingIssue::MemoryCeilingPressure,
            measure: ScalingMeasure::VerticalRam,
            metric_name: metric.into(),
            measured,
            ceiling,
            utilization_bps: ratio_bps(measured, 10_000),
            eta_seconds: None,
            summary: format!(
                "kernel memory stall detected (psi_mem_some_bps={}, psi_mem_full_bps={})",
                sample.psi_mem_some_avg10_bps, sample.psi_mem_full_avg10_bps
            ),
            recommendation: "raise cgroup MemoryHigh/MemoryMax or move up a vertical RAM tier"
                .into(),
        });
    }

    // 2. File descriptor ceiling -> RaiseDescriptorLimit
    if let (Some(open), Some(soft_limit)) = (sample.open_descriptors, sample.nofile_soft_limit) {
        let spendable = elastic_spendable(soft_limit);
        if spendable > 0 {
            let util = ratio_bps(open, spendable);
            let severity = if util >= 9_500 {
                Some(AdvisorySeverity::Critical)
            } else if util >= 8_000 {
                Some(AdvisorySeverity::Warn)
            } else {
                None
            };
            if let Some(sev) = severity {
                advisories.push(ScalingAdvisory {
                    severity: sev,
                    issue: ScalingIssue::DescriptorCeilingPressure,
                    measure: ScalingMeasure::RaiseDescriptorLimit,
                    metric_name: "open_descriptors".into(),
                    measured: open,
                    ceiling: spendable,
                    utilization_bps: util,
                    eta_seconds: burn_rate_eta_secs(
                        prev.and_then(|p| p.open_descriptors),
                        open,
                        spendable,
                        dt_secs,
                    ),
                    summary: format!(
                        "{open} open descriptors against spendable ceiling {spendable} (soft_limit={soft_limit})"
                    ),
                    recommendation: "raise LimitNOFILE in the systemd unit or inspect unclosed client/Spindle descriptors".into(),
                });
            }
        }
    }

    // 3. CPU saturation/throttling -> VerticalCpu
    let mut cpu_pressured = false;
    if sample.psi_cpu_some_avg10_bps >= 1_500 {
        cpu_pressured = true;
        let sev = if sample.psi_cpu_some_avg10_bps >= 3_500 {
            AdvisorySeverity::Critical
        } else {
            AdvisorySeverity::Warn
        };
        advisories.push(ScalingAdvisory {
            severity: sev,
            issue: ScalingIssue::CpuThrottleOrSaturation,
            measure: ScalingMeasure::VerticalCpu,
            metric_name: "psi_cpu_some_avg10_bps".into(),
            measured: u64::from(sample.psi_cpu_some_avg10_bps),
            ceiling: 10_000,
            utilization_bps: sample.psi_cpu_some_avg10_bps,
            eta_seconds: None,
            summary: format!(
                "CPU stall/throttling at {} bps against effective budget {} mCPU",
                sample.psi_cpu_some_avg10_bps, budget.effective_cpu_millicores
            ),
            recommendation: "raise cgroup CPUQuota or move up a vCPU tier while keeping zstd level 1 compression".into(),
        });
    }

    // 4. Storage I/O stall -> StorageTierUpgrade
    if sample.psi_io_full_avg10_bps >= 300 || sample.psi_io_some_avg10_bps >= 1_000 {
        let sev = if sample.psi_io_full_avg10_bps >= 1_000 || sample.psi_io_some_avg10_bps >= 3_000
        {
            AdvisorySeverity::Critical
        } else {
            AdvisorySeverity::Warn
        };
        let (metric_name, measured) = if sample.psi_io_full_avg10_bps >= 300 {
            (
                "psi_io_full_avg10_bps",
                u64::from(sample.psi_io_full_avg10_bps),
            )
        } else {
            (
                "psi_io_some_avg10_bps",
                u64::from(sample.psi_io_some_avg10_bps),
            )
        };
        let recommendation = match sample.storage_tier {
            StorageTier::RotationalOrStandardPd => {
                "standard persistent/rotational disk hit write-IOPS latency (pd-standard sustains roughly 33 write IOPS); widen projector coalescing, compact small segments, or upgrade to pd-balanced or NVMe"
            }
            StorageTier::SolidStateOrNvme => {
                "isolate noisy origins or check competing host I/O on the backing NVMe/SSD volume"
            }
            StorageTier::Unknown => {
                "check backing disk IOPS limits, widen projector coalescing, or move canonical/projection directories to faster SSD/NVMe storage"
            }
        };
        advisories.push(ScalingAdvisory {
            severity: sev,
            issue: ScalingIssue::StorageIoBottleneck,
            measure: ScalingMeasure::StorageTierUpgrade,
            metric_name: metric_name.into(),
            measured,
            ceiling: 10_000,
            utilization_bps: u32::try_from(measured).unwrap_or(u32::MAX),
            eta_seconds: None,
            summary: format!(
                "storage I/O pressure (psi_io_some_bps={}, psi_io_full_bps={}, tier={})",
                sample.psi_io_some_avg10_bps,
                sample.psi_io_full_avg10_bps,
                sample.storage_tier.as_str()
            ),
            recommendation: recommendation.into(),
        });
    }

    // 5. Canonical SQLite quota -> ExpandQuotaOrEnableRollingTtl
    let mut canonical_util_bps = 0u32;
    if let Some(used) = sample.canonical_used_bytes
        && sample.canonical_quota_bytes > 0
    {
        canonical_util_bps = ratio_bps(used, sample.canonical_quota_bytes);
        let severity = if canonical_util_bps >= 9_200 {
            Some(AdvisorySeverity::Critical)
        } else if canonical_util_bps >= 8_000 {
            Some(AdvisorySeverity::Warn)
        } else {
            None
        };
        if let Some(sev) = severity {
            advisories.push(ScalingAdvisory {
                severity: sev,
                issue: ScalingIssue::CanonicalQuotaExhaustion,
                measure: ScalingMeasure::ExpandQuotaOrEnableRollingTtl,
                metric_name: "canonical_used_bytes".into(),
                measured: used,
                ceiling: sample.canonical_quota_bytes,
                utilization_bps: canonical_util_bps,
                eta_seconds: burn_rate_eta_secs(
                    prev.and_then(|p| p.canonical_used_bytes),
                    used,
                    sample.canonical_quota_bytes,
                    dt_secs,
                ),
                summary: format!(
                    "canonical ledger uses {used} B of {} B quota",
                    sample.canonical_quota_bytes
                ),
                recommendation: "raise quota_bytes on a larger volume or enable snapshot-gated rolling TTL pruning so canonical custody stays bounded".into(),
            });
        }
    }

    // 6. Projection Parquet quota -> ExpandQuotaOrEnableRollingTtl
    if let Some(used) = sample.projection_used_bytes
        && sample.projection_quota_bytes > 0
    {
        let util = ratio_bps(used, sample.projection_quota_bytes);
        let severity = if util >= 9_200 {
            Some(AdvisorySeverity::Critical)
        } else if util >= 8_000 {
            Some(AdvisorySeverity::Warn)
        } else {
            None
        };
        if let Some(sev) = severity {
            advisories.push(ScalingAdvisory {
                severity: sev,
                issue: ScalingIssue::ProjectionQuotaExhaustion,
                measure: ScalingMeasure::ExpandQuotaOrEnableRollingTtl,
                metric_name: "projection_used_bytes".into(),
                measured: used,
                ceiling: sample.projection_quota_bytes,
                utilization_bps: util,
                eta_seconds: burn_rate_eta_secs(
                    prev.and_then(|p| p.projection_used_bytes),
                    used,
                    sample.projection_quota_bytes,
                    dt_secs,
                ),
                summary: format!(
                    "projection segments use {used} B of {} B quota",
                    sample.projection_quota_bytes
                ),
                recommendation: "compact projection segments, raise projection_quota_bytes, or enable snapshot-gated rolling TTL pruning".into(),
            });
        }
    }

    // 7. Projection manifest cap -> CompactProjectionSegments
    if let Some(manifest_bytes) = sample.projection_manifest_bytes
        && sample.projection_max_manifest_bytes > 0
    {
        let util = ratio_bps(manifest_bytes, sample.projection_max_manifest_bytes);
        let severity = if util >= 8_800 {
            Some(AdvisorySeverity::Critical)
        } else if util >= 7_000 {
            Some(AdvisorySeverity::Warn)
        } else {
            None
        };
        if let Some(sev) = severity {
            advisories.push(ScalingAdvisory {
                severity: sev,
                issue: ScalingIssue::ProjectionManifestCapApproaching,
                measure: ScalingMeasure::CompactProjectionSegments,
                metric_name: "projection_manifest_bytes".into(),
                measured: manifest_bytes,
                ceiling: sample.projection_max_manifest_bytes,
                utilization_bps: util,
                eta_seconds: burn_rate_eta_secs(
                    prev.and_then(|p| p.projection_manifest_bytes),
                    manifest_bytes,
                    sample.projection_max_manifest_bytes,
                    dt_secs,
                ),
                summary: format!(
                    "manifest.json is {manifest_bytes} B against {} B limit",
                    sample.projection_max_manifest_bytes
                ),
                recommendation: "compact small Parquet segments into larger files and prune expired entries to shrink manifest.json".into(),
            });
        }
    }

    // 8. Small-segment fragmentation -> CompactProjectionSegments
    if let (Some(seg_count), Some(used_bytes)) = (
        sample.projection_segment_count,
        sample.projection_used_bytes,
    ) && seg_count >= 256
    {
        let mean_bytes = used_bytes / seg_count;
        if mean_bytes < 256 * KIB {
            let sev = if seg_count >= 1_024 {
                AdvisorySeverity::Critical
            } else {
                AdvisorySeverity::Warn
            };
            advisories.push(ScalingAdvisory {
                severity: sev,
                issue: ScalingIssue::ProjectionSmallSegmentFragmentation,
                measure: ScalingMeasure::CompactProjectionSegments,
                metric_name: "projection_segment_count".into(),
                measured: seg_count,
                ceiling: 1_024,
                utilization_bps: ratio_bps(seg_count, 1_024),
                eta_seconds: burn_rate_eta_secs(
                    prev.and_then(|p| p.projection_segment_count),
                    seg_count,
                    1_024,
                    dt_secs,
                ),
                summary: format!(
                    "{seg_count} projection segments with mean size {mean_bytes} B (<256 KiB) inflate startup SHA-256 verification and manifest.json"
                ),
                recommendation: "compact small segment-*.parquet files into larger row groups and widen projector coalescing".into(),
            });
        }
    }

    // 9. Backing volume free space & overcommit -> ExpandBackingVolume
    let mut best_fs_advisory: Option<ScalingAdvisory> = None;
    for (label, total_opt, avail_opt, quota, used_opt) in [
        (
            "canonical_fs_avail_bytes",
            sample.canonical_fs_total_bytes,
            sample.canonical_fs_avail_bytes,
            sample.canonical_quota_bytes,
            sample.canonical_used_bytes,
        ),
        (
            "projection_fs_avail_bytes",
            sample.projection_fs_total_bytes,
            sample.projection_fs_avail_bytes,
            sample.projection_quota_bytes,
            sample.projection_used_bytes,
        ),
    ] {
        let (Some(total), Some(avail)) = (total_opt, avail_opt) else {
            continue;
        };
        if total == 0 {
            continue;
        }
        let avail_bps = ratio_bps(avail, total);
        let used_bps = 10_000u32.saturating_sub(avail_bps);
        let remaining_quota = quota.saturating_sub(used_opt.unwrap_or(0));
        let overcommitted = remaining_quota > 0 && avail < remaining_quota;
        let severity = if avail_bps <= 700 {
            Some(AdvisorySeverity::Critical)
        } else if avail_bps <= 1_500 || overcommitted {
            Some(AdvisorySeverity::Warn)
        } else {
            None
        };
        if let Some(sev) = severity {
            let reason = if overcommitted && avail_bps > 1_500 {
                format!(
                    "volume has {avail} B free, less than {remaining_quota} B unallocated configured quota headroom"
                )
            } else {
                format!(
                    "volume has {avail} B free of {total} B ({} bps used)",
                    used_bps
                )
            };
            let candidate = ScalingAdvisory {
                severity: sev,
                issue: ScalingIssue::BackingVolumeLowFreeSpace,
                measure: ScalingMeasure::ExpandBackingVolume,
                metric_name: label.into(),
                measured: total.saturating_sub(avail),
                ceiling: total,
                utilization_bps: used_bps,
                eta_seconds: None,
                summary: reason,
                recommendation: "expand the backing disk volume, reduce configured quotas to fit free space, or prune off-host verified snapshots".into(),
            };
            let replace = best_fs_advisory.as_ref().is_none_or(|cur| {
                candidate.severity > cur.severity
                    || (candidate.severity == cur.severity
                        && candidate.utilization_bps > cur.utilization_bps)
            });
            if replace {
                best_fs_advisory = Some(candidate);
            }
        }
    }
    if let Some(adv) = best_fs_advisory {
        advisories.push(adv);
    }

    // 10. Projection backlog lag -> StorageTierUpgrade (slow disk) or VerticalCpu
    if let Some(lag) = sample.projection_lag_rows
        && lag >= 4_096
    {
        let sev = if lag >= 32_768 {
            AdvisorySeverity::Critical
        } else {
            AdvisorySeverity::Warn
        };
        let (measure, rec) = match sample.storage_tier {
            StorageTier::RotationalOrStandardPd => (
                ScalingMeasure::StorageTierUpgrade,
                "projector falls behind canonical commits on slow disk; upgrade backing storage tier or compact/widen write batches",
            ),
            _ => (
                ScalingMeasure::VerticalCpu,
                "projector falls behind canonical commits; add vCPU headroom or keep zstd level 1 compression",
            ),
        };
        advisories.push(ScalingAdvisory {
            severity: sev,
            issue: ScalingIssue::ProjectionBacklogLag,
            measure,
            metric_name: "projection_lag_rows".into(),
            measured: lag,
            ceiling: 32_768,
            utilization_bps: ratio_bps(lag, 32_768),
            eta_seconds: None,
            summary: format!("projection trails canonical ledger by {lag} rows"),
            recommendation: rec.into(),
        });
    }

    // 11. Connection pool saturation -> RaiseConnectionLimit
    if sample.connection_limit > 0 {
        let active_u64 = u64::try_from(sample.active_connections).unwrap_or(u64::MAX);
        let limit_u64 = u64::try_from(sample.connection_limit).unwrap_or(u64::MAX);
        let util = ratio_bps(active_u64, limit_u64);
        let severity = if util >= 9_500 {
            Some(AdvisorySeverity::Critical)
        } else if util >= 8_000 {
            Some(AdvisorySeverity::Warn)
        } else {
            None
        };
        if let Some(sev) = severity {
            advisories.push(ScalingAdvisory {
                severity: sev,
                issue: ScalingIssue::ConnectionPoolSaturation,
                measure: ScalingMeasure::RaiseConnectionLimit,
                metric_name: "active_connections".into(),
                measured: active_u64,
                ceiling: limit_u64,
                utilization_bps: util,
                eta_seconds: None,
                summary: format!(
                    "{active_u64} active connections of {limit_u64} allowed"
                ),
                recommendation: "raise max_connections (up to 32) and LimitNOFILE, or coalesce callers through a local Spindle socket".into(),
            });
        }
    }

    // 12. Multi-origin fan-in pressure -> EdgePushdownFederation (justified distributed case)
    if sample.enrolled_origins >= 8
        && (sample.psi_io_some_avg10_bps >= 1_000
            || sample.projection_lag_rows.unwrap_or(0) >= 4_096
            || canonical_util_bps >= 8_000)
    {
        let sev = if sample.enrolled_origins >= 16 && sample.psi_io_full_avg10_bps >= 1_000 {
            AdvisorySeverity::Critical
        } else {
            AdvisorySeverity::Warn
        };
        advisories.push(ScalingAdvisory {
            severity: sev,
            issue: ScalingIssue::MultiOriginFanInPressure,
            measure: ScalingMeasure::EdgePushdownFederation,
            metric_name: "enrolled_origins".into(),
            measured: u64::try_from(sample.enrolled_origins).unwrap_or(u64::MAX),
            ceiling: 32,
            utilization_bps: ratio_bps(u64::try_from(sample.enrolled_origins).unwrap_or(u64::MAX), 32),
            eta_seconds: None,
            summary: format!(
                "{} enrolled origins under active ingest pressure (psi_io_some_bps={}, lag={}, canonical_util_bps={canonical_util_bps})",
                sample.enrolled_origins,
                sample.psi_io_some_avg10_bps,
                sample.projection_lag_rows.unwrap_or(0)
            ),
            recommendation: "central fan-in is saturating one node; keep dense raw traces in edge-local Spindle projections, forward compact summaries centrally, and fan out raw read predicates on demand".into(),
        });
    }

    // 13. Cold history burst candidate -> StatelessBurstOffload (justified distributed case)
    let constrained_host =
        budget.effective_memory_bytes <= 2 * GIB || budget.effective_cpu_millicores <= 2_000;
    let large_history = sample.projection_used_bytes.unwrap_or(0) >= 4 * GIB
        || sample.projection_segment_count.unwrap_or(0) >= 512;
    if constrained_host && large_history && (memory_severity.is_some() || cpu_pressured) {
        let used = sample.projection_used_bytes.unwrap_or(0);
        advisories.push(ScalingAdvisory {
            severity: AdvisorySeverity::Warn,
            issue: ScalingIssue::ColdHistoryBurstCandidate,
            measure: ScalingMeasure::StatelessBurstOffload,
            metric_name: "projection_used_bytes".into(),
            measured: used,
            ceiling: sample.projection_quota_bytes.max(4 * GIB),
            utilization_bps: ratio_bps(used, sample.projection_quota_bytes.max(4 * GIB)),
            eta_seconds: None,
            summary: format!(
                "constrained host ({} B RAM, {} mCPU) shows pressure over retained history ({used} B across {} segments)",
                budget.effective_memory_bytes,
                budget.effective_cpu_millicores,
                sample.projection_segment_count.unwrap_or(0)
            ),
            recommendation: "avoid paying 24/7 for a large central VM; keep the small collector and dispatch stateless workers over immutable archived object-store Parquet for multi-week sweeps".into(),
        });
    }

    advisories
}

fn escape_log_field(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => out.push('\''),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}
