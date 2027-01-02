//! Pure integer/basis-point evaluation rules and hysteresis tracker for scaling advisories.

use super::{
    AdvisorySeverity, CalculusConfig, CalculusEvent, GIB, KIB, ResourceBudget, RuntimeSample,
    ScalingAdvisory, ScalingIssue, ScalingMeasure, StorageTier,
};
use admission_kernel::telemetry::elastic_spendable;
use std::collections::BTreeMap;

const MAX_ETA_SECONDS: u64 = 30 * 86_400;
const BPS_SCALE: u128 = 10_000;

#[derive(Clone, Copy, Debug, Default)]
struct IssueState {
    consecutive_breach: u32,
    consecutive_critical: u32,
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
        let by_issue: BTreeMap<ScalingIssue, ScalingAdvisory> =
            advisories.into_iter().map(|a| (a.issue, a)).collect();

        let mut events = Vec::new();
        let confirm_needed = self.config.transient_confirm_samples;

        for (issue, advisory) in &by_issue {
            let state = self.issues.entry(*issue).or_default();
            state.consecutive_breach = state.consecutive_breach.saturating_add(1);
            if advisory.severity == AdvisorySeverity::Critical {
                state.consecutive_critical = state.consecutive_critical.saturating_add(1);
            } else {
                state.consecutive_critical = 0;
            }
            state.consecutive_healthy = 0;

            let required_for_severity = if advisory.severity == AdvisorySeverity::Critical
                && issue.immediate_on_critical()
            {
                1
            } else {
                confirm_needed
            };
            if state.consecutive_breach < required_for_severity {
                continue;
            }

            let escalated = matches!(
                (state.active_severity, advisory.severity),
                (Some(AdvisorySeverity::Warn), AdvisorySeverity::Critical)
            ) && state.consecutive_critical >= required_for_severity;
            let unconfirmed_escalation = matches!(
                (state.active_severity, advisory.severity),
                (Some(AdvisorySeverity::Warn), AdvisorySeverity::Critical)
            ) && state.consecutive_critical < required_for_severity;
            let cooldown_elapsed = state.last_emit_secs.is_none_or(|last| {
                elapsed_secs >= last && elapsed_secs - last >= self.config.cooldown_secs
            });

            if state.active_severity.is_none()
                || escalated
                || (cooldown_elapsed && !unconfirmed_escalation)
            {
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
            state.consecutive_critical = 0;
            state.consecutive_healthy = state.consecutive_healthy.saturating_add(1);
            if state.active_severity.is_some() {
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

struct RatioRule<'a> {
    issue: ScalingIssue,
    measure: ScalingMeasure,
    metric_name: &'a str,
    prev_measured: Option<u64>,
    measured: u64,
    ceiling: u64,
    warn_bps: u32,
    crit_bps: u32,
    dt_secs: u64,
    track_eta: bool,
    summary: String,
    recommendation: &'a str,
}

fn eval_ratio_rule(rule: RatioRule<'_>) -> Option<ScalingAdvisory> {
    if rule.ceiling == 0 {
        return None;
    }
    let util = ratio_bps(rule.measured, rule.ceiling);
    let severity = if util >= rule.crit_bps {
        AdvisorySeverity::Critical
    } else if util >= rule.warn_bps {
        AdvisorySeverity::Warn
    } else {
        return None;
    };
    Some(ScalingAdvisory {
        severity,
        issue: rule.issue,
        measure: rule.measure,
        metric_name: rule.metric_name.into(),
        measured: rule.measured,
        ceiling: rule.ceiling,
        utilization_bps: util,
        eta_seconds: rule
            .track_eta
            .then(|| {
                burn_rate_eta_secs(
                    rule.prev_measured,
                    rule.measured,
                    rule.ceiling,
                    rule.dt_secs,
                )
            })
            .flatten(),
        summary: rule.summary,
        recommendation: rule.recommendation.into(),
    })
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
                recommendation: "raise cgroup memory limit or add RAM capacity".into(),
            });
        }
    } else if sample.psi_mem_full_avg10_bps >= 200 || sample.psi_mem_some_avg10_bps >= 500 {
        let sev = if sample.psi_mem_full_avg10_bps >= 200 {
            AdvisorySeverity::Critical
        } else {
            AdvisorySeverity::Warn
        };
        memory_severity = Some(sev);
        let (metric, measured) = if sample.psi_mem_full_avg10_bps >= 200 {
            (
                "psi_mem_full_avg10_bps",
                u64::from(sample.psi_mem_full_avg10_bps),
            )
        } else {
            (
                "psi_mem_some_avg10_bps",
                u64::from(sample.psi_mem_some_avg10_bps),
            )
        };
        advisories.push(ScalingAdvisory {
            severity: sev,
            issue: ScalingIssue::MemoryCeilingPressure,
            measure: ScalingMeasure::VerticalRam,
            metric_name: metric.into(),
            measured,
            ceiling: 10_000,
            utilization_bps: ratio_bps(measured, 10_000),
            eta_seconds: None,
            summary: format!(
                "kernel memory stall detected (psi_mem_some_bps={}, psi_mem_full_bps={})",
                sample.psi_mem_some_avg10_bps, sample.psi_mem_full_avg10_bps
            ),
            recommendation: "raise cgroup memory limit or add RAM capacity".into(),
        });
    }

    // 2. File descriptor ceiling -> RaiseDescriptorLimit
    if let (Some(open), Some(soft_limit)) = (sample.open_descriptors, sample.nofile_soft_limit) {
        let spendable = elastic_spendable(soft_limit);
        if let Some(adv) = eval_ratio_rule(RatioRule {
            issue: ScalingIssue::DescriptorCeilingPressure,
            measure: ScalingMeasure::RaiseDescriptorLimit,
            metric_name: "open_descriptors",
            prev_measured: prev.and_then(|p| p.open_descriptors),
            measured: open,
            ceiling: spendable,
            warn_bps: 8_000,
            crit_bps: 9_500,
            dt_secs,
            track_eta: true,
            summary: format!(
                "{open} open descriptors against spendable ceiling {spendable} (soft_limit={soft_limit})"
            ),
            recommendation: "raise the process open-file descriptor limit or inspect unclosed client/Spindle descriptors",
        }) {
            advisories.push(adv);
        }
    }

    // 3. CPU saturation/throttling (with hypervisor steal attribution) -> VerticalCpu
    let mut cpu_pressured = false;
    if sample.psi_cpu_some_avg10_bps >= 1_500 {
        cpu_pressured = true;
        let sev = if sample.psi_cpu_some_avg10_bps >= 3_500 {
            AdvisorySeverity::Critical
        } else {
            AdvisorySeverity::Warn
        };
        let steal_bps = sample.cpu_steal_bps.unwrap_or(0);
        let (summary, recommendation) = if steal_bps >= 1_000 {
            (
                format!(
                    "CPU stall at {} bps against effective budget {} mCPU with hypervisor steal_bps={steal_bps}",
                    sample.psi_cpu_some_avg10_bps, budget.effective_cpu_millicores
                ),
                "hypervisor CPU steal is consuming guest cycles; reduce noisy-neighbor contention or move to dedicated vCPU capacity",
            )
        } else {
            (
                format!(
                    "CPU stall/throttling at {} bps against effective budget {} mCPU",
                    sample.psi_cpu_some_avg10_bps, budget.effective_cpu_millicores
                ),
                "raise cgroup CPU quota or add vCPU headroom while keeping zstd level 1 compression",
            )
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
            summary,
            recommendation: recommendation.into(),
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
                "rotational or standard network block storage hit I/O latency; widen projector flush intervals or upgrade to SSD/NVMe"
            }
            StorageTier::SolidStateOrNvme => {
                "isolate noisy origins or check competing host I/O on the backing NVMe/SSD volume"
            }
            StorageTier::Unknown => {
                "check backing disk IOPS limits, widen projector flush intervals, or move canonical/projection directories to SSD/NVMe storage"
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
    let canonical_util_bps = sample
        .canonical_used_bytes
        .map_or(0, |used| ratio_bps(used, sample.canonical_quota_bytes));
    if let Some(used) = sample.canonical_used_bytes
        && let Some(adv) = eval_ratio_rule(RatioRule {
            issue: ScalingIssue::CanonicalQuotaExhaustion,
            measure: ScalingMeasure::ExpandQuotaOrEnableRollingTtl,
            metric_name: "canonical_used_bytes",
            prev_measured: prev.and_then(|p| p.canonical_used_bytes),
            measured: used,
            ceiling: sample.canonical_quota_bytes,
            warn_bps: 8_000,
            crit_bps: 9_200,
            dt_secs,
            track_eta: true,
            summary: format!(
                "canonical ledger uses {used} B of {} B quota",
                sample.canonical_quota_bytes
            ),
            recommendation: "raise quota_bytes on a larger volume or archive older records off-host before rotating the ledger",
        })
    {
        advisories.push(adv);
    }

    // 6. Projection Parquet quota -> ExpandQuotaOrEnableRollingTtl
    if let Some(used) = sample.projection_used_bytes
        && let Some(adv) = eval_ratio_rule(RatioRule {
            issue: ScalingIssue::ProjectionQuotaExhaustion,
            measure: ScalingMeasure::ExpandQuotaOrEnableRollingTtl,
            metric_name: "projection_used_bytes",
            prev_measured: prev.and_then(|p| p.projection_used_bytes),
            measured: used,
            ceiling: sample.projection_quota_bytes,
            warn_bps: 8_000,
            crit_bps: 9_200,
            dt_secs,
            track_eta: true,
            summary: format!(
                "projection segments use {used} B of {} B quota",
                sample.projection_quota_bytes
            ),
            recommendation: "raise projection_quota_bytes on a larger volume or rebuild projection state from retained canonical records",
        })
    {
        advisories.push(adv);
    }

    // 7. Projection manifest cap -> CompactProjectionSegments
    if let Some(manifest_bytes) = sample.projection_manifest_bytes
        && let Some(adv) = eval_ratio_rule(RatioRule {
            issue: ScalingIssue::ProjectionManifestCapApproaching,
            measure: ScalingMeasure::CompactProjectionSegments,
            metric_name: "projection_manifest_bytes",
            prev_measured: prev.and_then(|p| p.projection_manifest_bytes),
            measured: manifest_bytes,
            ceiling: sample.projection_max_manifest_bytes,
            warn_bps: 7_000,
            crit_bps: 8_800,
            dt_secs,
            track_eta: true,
            summary: format!(
                "manifest.json is {manifest_bytes} B against {} B limit",
                sample.projection_max_manifest_bytes
            ),
            recommendation: "reduce retained projection scope or plan offline compaction; server-side compaction is not yet automated",
        })
    {
        advisories.push(adv);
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
                recommendation: "widen projector flush intervals on slow disks or reduce small-batch churn; server-side compaction is not yet automated".into(),
            });
        }
    }

    // 9. Backing volume free space & overcommit -> ExpandBackingVolume
    let mut best_fs_advisory: Option<ScalingAdvisory> = None;
    let fs_checks: Vec<(&str, Option<u64>, Option<u64>, u64)> = if sample.same_backing_fs {
        let canonical_remaining = sample
            .canonical_quota_bytes
            .saturating_sub(sample.canonical_used_bytes.unwrap_or(0));
        let projection_remaining = sample
            .projection_quota_bytes
            .saturating_sub(sample.projection_used_bytes.unwrap_or(0));
        vec![(
            "shared_fs_avail_bytes",
            sample
                .canonical_fs_total_bytes
                .or(sample.projection_fs_total_bytes),
            sample
                .canonical_fs_avail_bytes
                .or(sample.projection_fs_avail_bytes),
            canonical_remaining.saturating_add(projection_remaining),
        )]
    } else {
        vec![
            (
                "canonical_fs_avail_bytes",
                sample.canonical_fs_total_bytes,
                sample.canonical_fs_avail_bytes,
                sample
                    .canonical_quota_bytes
                    .saturating_sub(sample.canonical_used_bytes.unwrap_or(0)),
            ),
            (
                "projection_fs_avail_bytes",
                sample.projection_fs_total_bytes,
                sample.projection_fs_avail_bytes,
                sample
                    .projection_quota_bytes
                    .saturating_sub(sample.projection_used_bytes.unwrap_or(0)),
            ),
        ]
    };
    for (label, total_opt, avail_opt, remaining_quota) in fs_checks {
        let (Some(total), Some(avail)) = (total_opt, avail_opt) else {
            continue;
        };
        if total == 0 {
            continue;
        }
        let avail_bps = ratio_bps(avail, total);
        let used_bps = 10_000u32.saturating_sub(avail_bps);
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
                format!("volume has {avail} B free of {total} B ({used_bps} bps used)")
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
    let active_u64 = u64::try_from(sample.active_connections).unwrap_or(u64::MAX);
    let limit_u64 = u64::try_from(sample.connection_limit).unwrap_or(u64::MAX);
    if let Some(adv) = eval_ratio_rule(RatioRule {
        issue: ScalingIssue::ConnectionPoolSaturation,
        measure: ScalingMeasure::RaiseConnectionLimit,
        metric_name: "active_connections",
        prev_measured: None,
        measured: active_u64,
        ceiling: limit_u64,
        warn_bps: 8_000,
        crit_bps: 9_500,
        dt_secs,
        track_eta: false,
        summary: format!("{active_u64} active connections of {limit_u64} allowed"),
        recommendation: "raise max_connections (up to 32) and process open-file limits, or coalesce callers through a local Spindle socket",
    }) {
        advisories.push(adv);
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
        let origins_u64 = u64::try_from(sample.enrolled_origins).unwrap_or(u64::MAX);
        advisories.push(ScalingAdvisory {
            severity: sev,
            issue: ScalingIssue::MultiOriginFanInPressure,
            measure: ScalingMeasure::EdgePushdownFederation,
            metric_name: "enrolled_origins".into(),
            measured: origins_u64,
            ceiling: 32,
            utilization_bps: ratio_bps(origins_u64, 32),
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
        let ceiling = sample.projection_quota_bytes.max(4 * GIB);
        advisories.push(ScalingAdvisory {
            severity: AdvisorySeverity::Warn,
            issue: ScalingIssue::ColdHistoryBurstCandidate,
            measure: ScalingMeasure::StatelessBurstOffload,
            metric_name: "projection_used_bytes".into(),
            measured: used,
            ceiling,
            utilization_bps: ratio_bps(used, ceiling),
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
