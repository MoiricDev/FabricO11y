//! Host-envelope probing and non-blocking periodic scaling calculus for `fabric-server`.

use crate::Server;
use fabric::resources;
use fabric_core::scaling::{
    CalculusEvent, CalculusTracker, HostEnvelope, ResourceBudget, RuntimeSample, StorageTier,
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const CALCULUS_SAMPLE_INTERVAL: Duration = Duration::from_secs(15);

fn map_storage_tier(tier: resources::BlockStorageTier) -> StorageTier {
    match tier {
        resources::BlockStorageTier::Unknown => StorageTier::Unknown,
        resources::BlockStorageTier::RotationalOrStandardPd => StorageTier::RotationalOrStandardPd,
        resources::BlockStorageTier::SolidStateOrNvme => StorageTier::SolidStateOrNvme,
    }
}

pub(crate) fn probe_host_envelope(storage: &Path, projection: &Path) -> HostEnvelope {
    let mem = resources::process_memory();
    let canonical_fs = resources::fs_space(storage);
    let projection_fs = resources::fs_space(projection);
    let tier = match resources::storage_tier(projection) {
        resources::BlockStorageTier::Unknown => resources::storage_tier(storage),
        other => other,
    };
    let nofile_soft_limit = resources::descriptor_stats()
        .ok()
        .flatten()
        .map(|d| d.soft_limit);
    HostEnvelope {
        cgroup_memory_limit_bytes: mem.limit_bytes,
        host_memory_total_bytes: resources::host_memory_total_bytes(),
        effective_cpu_millicores: resources::effective_cpu_millicores(),
        canonical_fs_total_bytes: canonical_fs.map(|fs| fs.total_bytes),
        canonical_fs_avail_bytes: canonical_fs.map(|fs| fs.avail_bytes),
        projection_fs_total_bytes: projection_fs.map(|fs| fs.total_bytes),
        projection_fs_avail_bytes: projection_fs.map(|fs| fs.avail_bytes),
        storage_tier: map_storage_tier(tier),
        nofile_soft_limit,
    }
}

impl Server {
    pub fn scaling_budget(&self) -> &ResourceBudget {
        &self.budget
    }

    pub(crate) fn evaluate_calculus(
        &self,
        tracker: &mut CalculusTracker,
        epoch: Instant,
        connection_limit: usize,
        active_connections: usize,
    ) {
        let sample = self.sample_runtime(connection_limit, active_connections);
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
        connection_limit: usize,
        active_connections: usize,
    ) -> RuntimeSample {
        let memory = resources::process_memory();
        let psi = resources::psi_metrics();
        let descriptors = resources::descriptor_stats().ok().flatten();
        let canonical_used_bytes = self
            .ledger
            .try_lock()
            .ok()
            .and_then(|ledger| ledger.storage_stats().ok())
            .map(|stats| stats.used_bytes);
        let proj_stats = self
            .projection
            .try_lock()
            .ok()
            .map(|projection| (projection.stats(), projection.progress()));
        let projection_lag_rows = proj_stats.as_ref().and_then(|(_, progress)| {
            if self.reads.engine.is_some() {
                return None;
            }
            let canonical = self.reads.frontiers.try_read().ok()?;
            Some(
                canonical
                    .iter()
                    .map(|(origin, through)| {
                        through.saturating_sub(progress.frontiers.get(origin).copied().unwrap_or(0))
                    })
                    .max()
                    .unwrap_or(0),
            )
        });
        let canonical_fs = resources::fs_space(&self.storage_dir);
        let projection_fs = resources::fs_space(&self.projection_dir);
        RuntimeSample {
            memory_working_set_bytes: memory.working_set_bytes(),
            memory_limit_bytes: memory.limit_bytes,
            memory_spendable_bytes: memory.pressure_threshold_bytes(),
            psi_mem_some_avg10_bps: psi.mem_some_avg10_bps,
            psi_mem_full_avg10_bps: psi.mem_full_avg10_bps,
            psi_io_some_avg10_bps: psi.io_some_avg10_bps,
            psi_io_full_avg10_bps: psi.io_full_avg10_bps,
            psi_cpu_some_avg10_bps: psi.cpu_some_avg10_bps,
            open_descriptors: descriptors.map(|d| d.open_descriptors),
            nofile_soft_limit: descriptors.map(|d| d.soft_limit),
            canonical_used_bytes,
            canonical_quota_bytes: self.canonical_quota_bytes,
            projection_used_bytes: proj_stats.as_ref().map(|(s, _)| s.total_segment_bytes),
            projection_quota_bytes: self.projection_quota_bytes,
            projection_manifest_bytes: proj_stats.as_ref().map(|(s, _)| s.manifest_bytes),
            projection_max_manifest_bytes: proj_stats
                .as_ref()
                .map_or(0, |(s, _)| s.max_manifest_bytes as u64),
            projection_segment_count: proj_stats.as_ref().map(|(s, _)| s.segment_count as u64),
            canonical_fs_total_bytes: canonical_fs.map(|fs| fs.total_bytes),
            canonical_fs_avail_bytes: canonical_fs.map(|fs| fs.avail_bytes),
            projection_fs_total_bytes: projection_fs.map(|fs| fs.total_bytes),
            projection_fs_avail_bytes: projection_fs.map(|fs| fs.avail_bytes),
            projection_lag_rows,
            active_connections,
            connection_limit,
            enrolled_origins: self.enrolled_origins,
            storage_tier: self.budget.storage_tier,
        }
    }
}
