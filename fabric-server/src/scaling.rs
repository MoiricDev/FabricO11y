//! Host-envelope probing and non-blocking periodic scaling calculus for `fabric-server`.

use crate::Server;
use fabric::resources;
use fabric_core::scaling::{
    CalculusEvent, CalculusTracker, HostEnvelope, ResourceBudget, RuntimeSample, StorageTier,
    ratio_bps,
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const CALCULUS_SAMPLE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy)]
struct CachedProjection {
    used_bytes: u64,
    manifest_bytes: u64,
    max_manifest_bytes: u64,
    segment_count: u64,
    lag_rows: Option<u64>,
}

/// Retains the most recent lock-protected storage measurements and CPU steal
/// counters across `try_lock()` contention so busy queries never trigger false
/// recoveries or reset cooldowns.
#[derive(Default)]
pub(crate) struct SampleCache {
    canonical: Option<(u64, u64)>, // (used_bytes, spendable_bytes)
    projection: Option<CachedProjection>,
    steal_ticks: Option<(u64, u64)>, // (steal_ticks, total_ticks)
}

fn map_storage_tier(tier: resources::BlockStorageTier) -> StorageTier {
    match tier {
        resources::BlockStorageTier::Unknown => StorageTier::Unknown,
        resources::BlockStorageTier::RotationalOrStandardPd => StorageTier::RotationalOrStandardPd,
        resources::BlockStorageTier::SolidStateOrNvme => StorageTier::SolidStateOrNvme,
    }
}

pub(crate) fn probe_host_envelope(storage: &Path, projection: &Path) -> HostEnvelope {
    let mem = resources::process_memory();
    let tier = match resources::storage_tier(projection) {
        resources::BlockStorageTier::Unknown => resources::storage_tier(storage),
        other => other,
    };
    HostEnvelope {
        cgroup_memory_limit_bytes: mem.limit_bytes,
        host_memory_total_bytes: resources::host_memory_total_bytes(),
        effective_cpu_millicores: resources::effective_cpu_millicores(),
        storage_tier: map_storage_tier(tier),
    }
}

impl Server {
    pub fn scaling_budget(&self) -> &ResourceBudget {
        &self.budget
    }

    pub(crate) fn evaluate_calculus(
        &self,
        tracker: &mut CalculusTracker,
        cache: &mut SampleCache,
        epoch: Instant,
        connection_limit: usize,
        active_connections: usize,
    ) {
        let sample = self.sample_runtime(cache, connection_limit, active_connections);
        for event in tracker.observe(&sample, epoch.elapsed().as_secs()) {
            eprintln!("{}", event.format_log_line());
            if let CalculusEvent::Advisory(ref advisory) = event
                && let Some(telemetry) = &self.reads.telemetry
            {
                telemetry.scaling_advisory(advisory);
            }
        }
    }

    pub(crate) fn sample_runtime(
        &self,
        cache: &mut SampleCache,
        connection_limit: usize,
        active_connections: usize,
    ) -> RuntimeSample {
        let memory = resources::process_memory();
        let psi = resources::psi_metrics();
        let descriptors = resources::descriptor_stats().ok().flatten();
        let cpu_steal_bps = match (cache.steal_ticks, resources::cpu_steal_ticks()) {
            (Some((prev_s, prev_t)), Some((curr_s, curr_t))) => {
                cache.steal_ticks = Some((curr_s, curr_t));
                if curr_t > prev_t && curr_s >= prev_s {
                    Some(ratio_bps(curr_s - prev_s, curr_t - prev_t).min(10_000))
                } else {
                    None
                }
            }
            (None, Some(curr)) => {
                cache.steal_ticks = Some(curr);
                None
            }
            _ => None,
        };
        if let Ok(ledger) = self.ledger.try_lock()
            && let Ok(stats) = ledger.storage_stats()
        {
            cache.canonical = Some((stats.used_bytes, stats.spendable_bytes));
        }
        if let Ok(projection) = self.projection.try_lock() {
            let stats = projection.stats();
            let lag_rows = if self.reads.engine.is_some() {
                None
            } else if let Ok(canonical) = self.reads.frontiers.try_read() {
                let progress = projection.progress();
                Some(
                    canonical
                        .iter()
                        .filter(|(origin, _)| {
                            self.reads
                                .telemetry
                                .as_ref()
                                .is_none_or(|t| t.tracks(origin))
                        })
                        .map(|(origin, through)| {
                            through.saturating_sub(
                                progress.frontiers.get(origin).copied().unwrap_or(0),
                            )
                        })
                        .max()
                        .unwrap_or(0),
                )
            } else {
                cache.projection.and_then(|p| p.lag_rows)
            };
            cache.projection = Some(CachedProjection {
                used_bytes: stats.total_segment_bytes,
                manifest_bytes: stats.manifest_bytes,
                max_manifest_bytes: stats.max_manifest_bytes as u64,
                segment_count: stats.segment_count as u64,
                lag_rows,
            });
        }
        let canonical_fs = resources::fs_space(&self.storage_dir);
        let projection_fs = resources::fs_space(&self.projection_dir);
        let same_backing_fs = match (canonical_fs, projection_fs) {
            (Some(a), Some(b)) => a.dev_id != 0 && a.dev_id == b.dev_id,
            _ => false,
        };
        let (canonical_used_bytes, canonical_quota_bytes) = match cache.canonical {
            Some((used, spendable)) => (Some(used), spendable),
            None => (None, self.canonical_quota_bytes),
        };
        RuntimeSample {
            memory_working_set_bytes: memory.working_set_bytes(),
            memory_limit_bytes: memory.limit_bytes,
            memory_spendable_bytes: memory.pressure_threshold_bytes(),
            psi_mem_some_avg10_bps: psi.mem_some_avg10_bps,
            psi_mem_full_avg10_bps: psi.mem_full_avg10_bps,
            psi_io_some_avg10_bps: psi.io_some_avg10_bps,
            psi_io_full_avg10_bps: psi.io_full_avg10_bps,
            psi_cpu_some_avg10_bps: psi.cpu_some_avg10_bps,
            cpu_steal_bps,
            open_descriptors: descriptors.map(|d| d.open_descriptors),
            nofile_soft_limit: descriptors.map(|d| d.soft_limit),
            canonical_used_bytes,
            canonical_quota_bytes,
            projection_used_bytes: cache.projection.map(|p| p.used_bytes),
            projection_quota_bytes: self.projection_quota_bytes,
            projection_manifest_bytes: cache.projection.map(|p| p.manifest_bytes),
            projection_max_manifest_bytes: cache.projection.map_or(0, |p| p.max_manifest_bytes),
            projection_segment_count: cache.projection.map(|p| p.segment_count),
            canonical_fs_total_bytes: canonical_fs.map(|fs| fs.total_bytes),
            canonical_fs_avail_bytes: canonical_fs.map(|fs| fs.avail_bytes),
            projection_fs_total_bytes: projection_fs.map(|fs| fs.total_bytes),
            projection_fs_avail_bytes: projection_fs.map(|fs| fs.avail_bytes),
            same_backing_fs,
            projection_lag_rows: cache.projection.and_then(|p| p.lag_rows),
            active_connections,
            connection_limit,
            enrolled_origins: self.enrolled_origins,
            storage_tier: self.budget.storage_tier,
        }
    }
}
