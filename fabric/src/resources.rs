//! Linux observations shared by the services that apply elastic resource budgets.

use admission_kernel::telemetry::elastic_spendable;
use serde::Serialize;
use std::{
    fs, io,
    path::{Component, Path},
};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const PROCESS_CGROUP: &str = "/proc/self/cgroup";

#[derive(Default)]
pub struct MemoryPressure {
    sample: Option<WorkingSet>,
    pub limit_bytes: Option<u64>,
    pub pressured: bool,
}

impl MemoryPressure {
    pub fn working_set_bytes(&self) -> Option<u64> {
        self.sample.as_ref().map(|s| s.working_set_bytes)
    }

    pub fn pressure_threshold_bytes(&self) -> Option<u64> {
        self.sample.as_ref().map(|s| s.pressure_threshold_bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DescriptorStats {
    pub soft_limit: u64,
    pub spendable: u64,
    pub open_descriptors: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PsiMetrics {
    pub mem_some_avg10_bps: u32,
    pub mem_full_avg10_bps: u32,
    pub io_some_avg10_bps: u32,
    pub io_full_avg10_bps: u32,
    pub cpu_some_avg10_bps: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FsSpace {
    pub total_bytes: u64,
    pub avail_bytes: u64,
    pub dev_id: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockStorageTier {
    #[default]
    Unknown,
    RotationalOrStandardPd,
    SolidStateOrNvme,
}

#[derive(Serialize)]
struct WorkingSet {
    working_set_bytes: u64,
    pressure_threshold_bytes: u64,
}

fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

// Inactive file pages can be reclaimed by the kernel under pressure.
fn inactive_file_bytes(directory: &Path) -> u64 {
    fs::read_to_string(directory.join("memory.stat"))
        .ok()
        .and_then(|stat| {
            stat.lines()
                .find_map(|line| line.strip_prefix("inactive_file "))
                .and_then(|bytes| bytes.trim().parse().ok())
        })
        .unwrap_or(0)
}

fn cgroup_v2_relative_path(membership: &str) -> Option<&Path> {
    let path = membership
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?;
    let relative = Path::new(path).strip_prefix("/").ok()?;
    if relative
        .components()
        .any(|part| part == Component::ParentDir)
    {
        return None;
    }
    Some(relative)
}

fn cgroup_start_relative<'a>(root: &Path, membership: &'a str) -> Option<&'a Path> {
    let relative = cgroup_v2_relative_path(membership)?;
    if root.join(relative).exists() {
        Some(relative)
    } else if root.exists() {
        // Containerized host-cgroupns view: /proc/self/cgroup names a host path
        // absent from the container's /sys/fs/cgroup mount root.
        Some(Path::new(""))
    } else {
        None
    }
}

fn memory_inputs(root: &Path, membership: &str) -> MemoryPressure {
    let Some(relative) = cgroup_start_relative(root, membership) else {
        return MemoryPressure::default();
    };
    let mut inputs = MemoryPressure::default();
    for directory in relative.ancestors() {
        let directory = root.join(directory);
        let limit = ["memory.high", "memory.max"]
            .iter()
            .filter_map(|file| number(&directory.join(file)))
            .min();
        if let Some(limit) = limit {
            inputs.limit_bytes = Some(inputs.limit_bytes.map_or(limit, |prior| prior.min(limit)));
            if let Some(current) = number(&directory.join("memory.current")) {
                let working_set_bytes = current.saturating_sub(inactive_file_bytes(&directory));
                let pressure_threshold_bytes = elastic_spendable(limit);
                let pressured =
                    working_set_bytes > 0 && working_set_bytes >= pressure_threshold_bytes;
                if inputs.sample.is_none() || (pressured && !inputs.pressured) {
                    inputs.sample = Some(WorkingSet {
                        working_set_bytes,
                        pressure_threshold_bytes,
                    });
                }
                inputs.pressured |= pressured;
            }
        }
    }
    inputs
}

pub fn process_memory() -> MemoryPressure {
    let membership = fs::read_to_string(PROCESS_CGROUP).unwrap_or_default();
    memory_inputs(Path::new(CGROUP_ROOT), &membership)
}

pub const DEFAULT_RECEIVER_CONNECTIONS: usize = 16;
pub const MAX_RECEIVER_CONNECTIONS: usize = 32;
pub const RECEIVER_PRESSURE_SAMPLE_MS: u64 = 100;

#[derive(Serialize)]
struct DescriptorBudget {
    soft_limit: u64,
    spendable: u64,
    // The directory scan itself consumes one descriptor for turnover.
    open_descriptors: u64,
}

impl DescriptorBudget {
    fn pressure(&self) -> bool {
        self.open_descriptors >= self.spendable
    }
}

fn descriptor_budget() -> io::Result<Option<DescriptorBudget>> {
    use rustix::fs::{Mode, OFlags, RawDir, open};
    use rustix::process::{Resource, getrlimit};
    use std::mem::MaybeUninit;

    let Some(soft_limit) = getrlimit(Resource::Nofile).current else {
        return Ok(None);
    };
    let dir_fd = open(
        "/proc/self/fd",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
    let mut iter = RawDir::new(&dir_fd, &mut buf);
    let mut open_descriptors = 0_u64;
    while let Some(entry) = iter.next() {
        let entry = entry.map_err(io::Error::from)?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        open_descriptors = open_descriptors.saturating_add(1);
    }
    Ok(Some(DescriptorBudget {
        soft_limit,
        spendable: elastic_spendable(soft_limit),
        open_descriptors,
    }))
}

/// Keep a single connection trial if the descriptor budget is exhausted.
fn connection_cap(
    configured: usize,
    sample: &io::Result<Option<DescriptorBudget>>,
) -> (usize, &'static str) {
    match sample {
        Ok(Some(budget)) => {
            let available = budget
                .spendable
                .saturating_sub(budget.open_descriptors)
                .max(1);
            let cap = configured.min(usize::try_from(available).unwrap_or(usize::MAX));
            (cap, "rlimit_nofile_and_proc_fd")
        }
        Err(error) if is_resource_error(error) => (configured.min(1), "descriptor_resource_error"),
        _ => (configured, "configured"),
    }
}

pub fn connection_limit(configured: usize) -> usize {
    connection_cap(configured, &descriptor_budget()).0
}

/// Linux cannot safely lend more descriptors to optional work at this boundary.
pub fn descriptor_pressure() -> bool {
    match descriptor_budget() {
        Ok(budget) => budget.as_ref().is_some_and(DescriptorBudget::pressure),
        Err(error) => is_resource_error(&error),
    }
}

/// Values sampled in the process that emits the report.
#[derive(Serialize)]
pub struct ReceiverResources {
    configured_connection_limit: usize,
    pub connection_limit: usize,
    connection_limit_source: &'static str,
    descriptors: Option<DescriptorBudget>,
    descriptor_pressure: Option<bool>,
    descriptor_pressure_source: &'static str,
    cgroup_limit_bytes: Option<u64>,
    memory: Option<WorkingSet>,
    memory_pressure: Option<bool>,
    memory_pressure_source: &'static str,
    sample_interval_ms: u64,
}

pub fn receiver_resources(configured: usize) -> ReceiverResources {
    let sample = descriptor_budget();
    let (descriptor_pressure, descriptor_pressure_source) = match &sample {
        Ok(Some(budget)) => (Some(budget.pressure()), "rlimit_nofile_and_proc_fd"),
        Err(error) if is_resource_error(error) => (Some(true), "descriptor_resource_error"),
        _ => (None, "missing"),
    };
    let (connection_limit, connection_limit_source) = connection_cap(configured, &sample);
    let descriptors = sample.ok().flatten();
    let memory = process_memory();
    let memory_sampled = memory.sample.is_some();
    ReceiverResources {
        configured_connection_limit: configured,
        connection_limit,
        connection_limit_source,
        descriptors,
        descriptor_pressure,
        descriptor_pressure_source,
        cgroup_limit_bytes: memory.limit_bytes,
        memory: memory.sample,
        memory_pressure: memory_sampled.then_some(memory.pressured),
        memory_pressure_source: if memory_sampled {
            "cgroup_v2_working_set"
        } else {
            "missing"
        },
        sample_interval_ms: RECEIVER_PRESSURE_SAMPLE_MS,
    }
}

pub fn is_resource_error(error: &io::Error) -> bool {
    use rustix::io::Errno;
    [Errno::MFILE, Errno::NFILE, Errno::NOBUFS, Errno::NOMEM]
        .iter()
        .any(|errno| error.raw_os_error() == Some(errno.raw_os_error()))
}

pub fn descriptor_stats() -> io::Result<Option<DescriptorStats>> {
    Ok(descriptor_budget()?.map(|b| DescriptorStats {
        soft_limit: b.soft_limit,
        spendable: b.spendable,
        open_descriptors: b.open_descriptors,
    }))
}

fn parse_cpu_max(text: &str) -> Option<u32> {
    let mut parts = text.split_whitespace();
    let quota_str = parts.next()?;
    let period_str = parts.next()?;
    if quota_str == "max" {
        return None;
    }
    let quota: u128 = quota_str.parse().ok()?;
    let period: u128 = period_str.parse().ok()?;
    if quota == 0 || period == 0 {
        return None;
    }
    let millicores = (quota.saturating_mul(1_000) / period).max(1);
    Some(u32::try_from(millicores.min(u128::from(u32::MAX))).unwrap_or(u32::MAX))
}

fn cpu_millicores_from_cgroup(root: &Path, membership: &str) -> Option<u32> {
    let relative = cgroup_start_relative(root, membership)?;
    let mut limit: Option<u32> = None;
    for directory in relative.ancestors() {
        let Ok(raw) = fs::read_to_string(root.join(directory).join("cpu.max")) else {
            continue;
        };
        if let Some(mcpu) = parse_cpu_max(&raw) {
            limit = Some(limit.map_or(mcpu, |prior| prior.min(mcpu)));
        }
    }
    limit
}

/// Parses aggregate `(steal_ticks, total_ticks)` from `/proc/stat` (`cpu ` line).
/// Sums the first 8 columns (`user..=steal`); `guest`/`guest_nice` are already included in `user`/`nice`.
pub fn parse_proc_stat_cpu_steal(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|line| line.starts_with("cpu "))?;
    let mut total = 0u64;
    let mut steal = None;
    for (idx, field) in line.split_whitespace().skip(1).take(8).enumerate() {
        let ticks: u64 = field.parse().ok()?;
        total = total.checked_add(ticks)?;
        if idx == 7 {
            steal = Some(ticks);
        }
    }
    Some((steal?, total))
}

pub fn cpu_steal_ticks() -> Option<(u64, u64)> {
    let text = fs::read_to_string("/proc/stat").ok()?;
    parse_proc_stat_cpu_steal(&text)
}

pub fn effective_cpu_millicores() -> Option<u32> {
    let host = std::thread::available_parallelism()
        .ok()
        .map(|n| u32::try_from(n.get().saturating_mul(1_000)).unwrap_or(u32::MAX));
    let membership = fs::read_to_string(PROCESS_CGROUP).unwrap_or_default();
    let cgroup = cpu_millicores_from_cgroup(Path::new(CGROUP_ROOT), &membership);
    match (cgroup, host) {
        (Some(c), Some(h)) => Some(c.min(h)),
        (Some(c), None) => Some(c),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    }
}

fn parse_meminfo_total_bytes(text: &str) -> Option<u64> {
    let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    kb.checked_mul(1_024)
}

pub fn host_memory_total_bytes() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    parse_meminfo_total_bytes(&text)
}

fn parse_pct_to_bps(value: &str) -> Option<u32> {
    let (whole_str, frac_str) = match value.split_once('.') {
        Some((w, f)) => (w, f),
        None => (value, ""),
    };
    let whole: u32 = whole_str.parse().ok()?;
    let mut frac_digits = frac_str.bytes().take(2);
    let tens = match frac_digits.next() {
        Some(b) if b.is_ascii_digit() => u32::from(b - b'0'),
        Some(_) => return None,
        None => 0,
    };
    let ones = match frac_digits.next() {
        Some(b) if b.is_ascii_digit() => u32::from(b - b'0'),
        Some(_) => return None,
        None => 0,
    };
    let bps = whole
        .saturating_mul(100)
        .saturating_add(tens * 10 + ones)
        .min(10_000);
    Some(bps)
}

fn parse_psi_avg10_bps(text: &str) -> (u32, u32) {
    let mut some = 0u32;
    let mut full = 0u32;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let kind = fields.next();
        let avg10 = fields
            .find_map(|field| field.strip_prefix("avg10="))
            .and_then(parse_pct_to_bps);
        if let Some(bps) = avg10 {
            match kind {
                Some("some") => some = bps,
                Some("full") => full = bps,
                _ => {}
            }
        }
    }
    (some, full)
}

pub fn psi_metrics() -> PsiMetrics {
    let (mem_some_avg10_bps, mem_full_avg10_bps) = fs::read_to_string("/proc/pressure/memory")
        .ok()
        .map(|s| parse_psi_avg10_bps(&s))
        .unwrap_or((0, 0));
    let (io_some_avg10_bps, io_full_avg10_bps) = fs::read_to_string("/proc/pressure/io")
        .ok()
        .map(|s| parse_psi_avg10_bps(&s))
        .unwrap_or((0, 0));
    let (cpu_some_avg10_bps, _) = fs::read_to_string("/proc/pressure/cpu")
        .ok()
        .map(|s| parse_psi_avg10_bps(&s))
        .unwrap_or((0, 0));
    PsiMetrics {
        mem_some_avg10_bps,
        mem_full_avg10_bps,
        io_some_avg10_bps,
        io_full_avg10_bps,
        cpu_some_avg10_bps,
    }
}

pub fn fs_space(path: &Path) -> Option<FsSpace> {
    use std::os::unix::fs::MetadataExt;
    let resolved = path.ancestors().find(|p| p.exists())?;
    let stats = rustix::fs::statvfs(resolved).ok()?;
    // Per POSIX statvfs, f_frsize is the fundamental block unit for f_blocks/f_bavail.
    let block = if stats.f_frsize > 0 {
        stats.f_frsize
    } else {
        stats.f_bsize
    };
    let dev_id = fs::metadata(resolved).ok().map(|m| m.dev()).unwrap_or(0);
    Some(FsSpace {
        total_bytes: stats.f_blocks.saturating_mul(block),
        avail_bytes: stats.f_bavail.saturating_mul(block),
        dev_id,
    })
}

pub fn storage_tier(path: &Path) -> BlockStorageTier {
    use std::os::unix::fs::MetadataExt;
    let Some(resolved) = path.ancestors().find(|p| p.exists()) else {
        return BlockStorageTier::Unknown;
    };
    let Ok(meta) = fs::metadata(resolved) else {
        return BlockStorageTier::Unknown;
    };
    let dev = meta.dev();
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff);
    let minor = (dev & 0xff) | ((dev >> 12) & !0xff);
    let base = Path::new("/sys/dev/block").join(format!("{major}:{minor}"));
    for candidate in [
        base.join("queue/rotational"),
        base.join("../queue/rotational"),
    ] {
        if let Ok(text) = fs::read_to_string(candidate) {
            return match text.trim() {
                "1" => BlockStorageTier::RotationalOrStandardPd,
                "0" => BlockStorageTier::SolidStateOrNvme,
                _ => BlockStorageTier::Unknown,
            };
        }
    }
    BlockStorageTier::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_descriptor_exhaustion_keeps_only_one_trial() {
        let exhausted = Err(rustix::io::Errno::MFILE.into());
        assert_eq!(
            connection_cap(32, &exhausted),
            (1, "descriptor_resource_error")
        );
        let missing = Err(rustix::io::Errno::NOENT.into());
        assert_eq!(connection_cap(32, &missing), (32, "configured"));
        assert_eq!(connection_cap(32, &Ok(None)), (32, "configured"));
    }

    #[test]
    fn reads_limits_above_deep_cgroup_descendants() {
        let temp = tempfile::tempdir().unwrap();
        let relative = format!("slice/{}service", "child/".repeat(40));
        let root = temp.path();
        fs::create_dir_all(root.join(&relative)).unwrap();
        fs::write(root.join("slice/memory.max"), "400").unwrap();
        fs::write(root.join("slice/memory.current"), "300").unwrap();
        let inputs = memory_inputs(root, &format!("0::/{relative}"));
        assert_eq!(inputs.limit_bytes, Some(400));
        assert!(inputs.pressured);
    }

    #[test]
    fn resolves_ancestor_limits_and_pressure_separately() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("slice/service")).unwrap();
        for (file, value) in [
            ("memory.max", "max"),
            ("slice/memory.high", "67108864"),
            ("slice/memory.max", "134217728"),
            ("slice/memory.current", "50331648"),
            ("slice/service/memory.max", "268435456"),
            ("slice/service/memory.current", "2097152"),
        ] {
            fs::write(root.join(file), value).unwrap();
        }
        let inputs = memory_inputs(root, "0::/slice/service\n");
        assert!(inputs.pressured);
        assert_eq!(inputs.limit_bytes, Some(64 * 1024 * 1024));
        fs::write(root.join("slice/memory.current"), "50331647").unwrap();
        assert!(!memory_inputs(root, "0::/slice/service").pressured);
        fs::write(root.join("slice/memory.current"), "65000000").unwrap();
        fs::write(
            root.join("slice/memory.stat"),
            "anon 8388608\ninactive_file 40000000\n",
        )
        .unwrap();
        assert!(!memory_inputs(root, "0::/slice/service").pressured);
        assert_eq!(memory_inputs(root, "0::/../slice").limit_bytes, None);
    }

    #[test]
    fn parses_cpu_max_meminfo_and_psi_without_floats() {
        assert_eq!(parse_cpu_max("50000 100000\n"), Some(500));
        assert_eq!(parse_cpu_max("200000 100000\n"), Some(2_000));
        assert_eq!(parse_cpu_max("max 100000\n"), None);
        assert_eq!(parse_cpu_max("0 100000\n"), None);
        assert_eq!(parse_cpu_max("100 0\n"), None);

        let meminfo = "MemTotal:       974848 kB\nMemFree:        123456 kB\n";
        assert_eq!(parse_meminfo_total_bytes(meminfo), Some(974_848 * 1_024));
        assert_eq!(parse_meminfo_total_bytes("MemFree: 123 kB\n"), None);

        let psi = "some avg10=12.34 avg60=1.20 avg300=0.00 total=999\nfull avg10=3.05 avg60=0.00 avg300=0.00 total=12\n";
        assert_eq!(parse_psi_avg10_bps(psi), (1_234, 305));
        assert_eq!(
            parse_psi_avg10_bps("some avg10=100.00\nfull avg10=0.5\n"),
            (10_000, 50)
        );
        assert_eq!(parse_psi_avg10_bps("malformed"), (0, 0));
    }

    #[test]
    fn falls_back_to_cgroup_root_when_host_cgroupns_path_missing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("memory.max"), "536870912").unwrap();
        fs::write(root.join("memory.current"), "450000000").unwrap();
        fs::write(root.join("cpu.max"), "150000 100000\n").unwrap();
        let membership = "0::/system.slice/docker-missing.scope\n";
        let inputs = memory_inputs(root, membership);
        assert_eq!(inputs.limit_bytes, Some(536_870_912));
        assert!(inputs.pressured);
        assert_eq!(cpu_millicores_from_cgroup(root, membership), Some(1_500));
        assert_eq!(memory_inputs(root, "0::/../escape").limit_bytes, None);
    }

    #[test]
    fn parses_proc_stat_cpu_steal_without_double_counting_guest() {
        let stat = "cpu  100 10 40 800 20 5 5 20 50 7\ncpu0 50 5 20 400 10 2 3 10 25 3\n";
        assert_eq!(parse_proc_stat_cpu_steal(stat), Some((20, 1_000)));
        assert_eq!(
            parse_proc_stat_cpu_steal("cpu  10 0 10 70 0 0 0 10\n"),
            Some((10, 100))
        );
        assert_eq!(parse_proc_stat_cpu_steal("cpu  10 0 10 70\n"), None);
        assert_eq!(parse_proc_stat_cpu_steal("intr 0 1 2\n"), None);
    }

    #[test]
    fn descriptor_budget_raw_dir_matches_positive_count() {
        let budget = descriptor_budget().unwrap().unwrap();
        assert!(budget.open_descriptors >= 1);
        assert!(budget.soft_limit >= 1);
    }
}
