//! Kernel PSI, memory/swap/zram0, mount utilization (`statvfs`), and optional GPU sysfs readers.

use fabric_core::{
    GpuDeviceStats, HostWork, MemorySnapshot, MountUsage, PsiMetrics, PsiResource, ZramStats,
};
use rustix::fs::statvfs;
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Reads host hostname cleanly from `/etc/hostname` or `/proc/sys/kernel/hostname`.
#[must_use]
pub fn read_hostname() -> String {
    for p in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
        if let Ok(raw) = fs::read_to_string(p) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    "localhost".into()
}

/// Reads `/proc/pressure/{cpu,memory,io}` cleanly (returns zeros if PSI is disabled).
#[must_use]
pub fn read_psi_metrics() -> PsiMetrics {
    let (cpu_some, cpu_full) = read_psi_file("/proc/pressure/cpu");
    let (memory_some, memory_full) = read_psi_file("/proc/pressure/memory");
    let (io_some, io_full) = read_psi_file("/proc/pressure/io");
    PsiMetrics {
        cpu_some,
        cpu_full,
        memory_some,
        memory_full,
        io_some,
        io_full,
    }
}

fn read_psi_file(path: &str) -> (PsiResource, PsiResource) {
    let Ok(text) = fs::read_to_string(path) else {
        return (PsiResource::default(), PsiResource::default());
    };
    let mut some = PsiResource::default();
    let mut full = PsiResource::default();
    for line in text.lines() {
        let parsed = parse_psi_line(line);
        if line.starts_with("some ") {
            some = parsed;
        } else if line.starts_with("full ") {
            full = parsed;
        }
    }
    (some, full)
}

fn parse_psi_line(line: &str) -> PsiResource {
    let mut res = PsiResource::default();
    for part in line.split_whitespace().skip(1) {
        if let Some((k, v)) = part.split_once('=') {
            match k {
                "avg10" => res.avg10 = v.parse().unwrap_or(0.0),
                "avg60" => res.avg60 = v.parse().unwrap_or(0.0),
                "avg300" => res.avg300 = v.parse().unwrap_or(0.0),
                "total" => res.total_usec = v.parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    res
}

/// Reads the CPU and physical disk counters. A file that cannot be read leaves zeros.
#[must_use]
pub fn read_host_work() -> HostWork {
    let mut work = fs::read_to_string("/proc/stat")
        .map(|stat| parse_cpu_ticks(&stat))
        .unwrap_or_default();
    if let Ok(stats) = fs::read_to_string("/proc/diskstats") {
        (work.disk_read_bytes, work.disk_write_bytes) = sum_disk_bytes(&stats, |name| {
            // Partitions, loop devices, zram, and device-mapper volumes have no `device` link.
            Path::new("/sys/block").join(name).join("device").exists()
        });
    }
    work
}

fn parse_cpu_ticks(stat: &str) -> HostWork {
    let mut work = HostWork::default();
    for line in stat.lines().take_while(|line| line.starts_with("cpu")) {
        if !line.starts_with("cpu ") {
            work.cpus += 1;
            continue;
        }
        // user nice system idle iowait irq softirq steal; guest time is already part of user.
        for (i, ticks) in line.split_whitespace().skip(1).take(8).enumerate() {
            let ticks = ticks.parse::<u64>().unwrap_or(0);
            work.cpu_total_ticks += ticks;
            if !matches!(i, 3 | 4) {
                work.cpu_busy_ticks += ticks;
            }
        }
    }
    work
}

/// Bytes read and written by the devices `physical` accepts.
fn sum_disk_bytes(stats: &str, physical: impl Fn(&str) -> bool) -> (u64, u64) {
    const SECTOR_BYTES: u64 = 512;
    let (mut read, mut written) = (0, 0);
    for line in stats.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let sectors = |i: usize| fields.get(i).and_then(|f| f.parse::<u64>().ok());
        if let (Some(name), Some(r), Some(w)) = (fields.get(2), sectors(5), sectors(9))
            && r + w > 0
            && physical(name)
        {
            read += r * SECTOR_BYTES;
            written += w * SECTOR_BYTES;
        }
    }
    (read, written)
}

/// Reads `/proc/meminfo` and `/sys/block/zram0/mm_stat`.
#[must_use]
pub fn read_memory_snapshot() -> MemorySnapshot {
    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;

    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            let mut parts = line.split_whitespace();
            let Some(key) = parts.next() else {
                continue;
            };
            let Some(val_kb) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
                continue;
            };
            let bytes = val_kb.saturating_mul(1024);
            match key {
                "MemTotal:" => mem_total = bytes,
                "MemAvailable:" => mem_avail = bytes,
                "SwapTotal:" => swap_total = bytes,
                "SwapFree:" => swap_free = bytes,
                _ => {}
            }
        }
    }

    let zram = read_zram0_stats();

    MemorySnapshot {
        mem_total_bytes: mem_total,
        mem_available_bytes: mem_avail,
        swap_total_bytes: swap_total,
        swap_used_bytes: swap_total.saturating_sub(swap_free),
        zram,
    }
}

fn read_zram0_stats() -> Option<ZramStats> {
    let raw = fs::read_to_string("/sys/block/zram0/mm_stat").ok()?;
    let nums: Vec<u64> = raw
        .split_whitespace()
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    let orig = nums[0];
    let compr = nums[1];
    let mem_used_total = nums[2];
    let mem_limit = nums[3];
    let same_pages = nums.get(5).copied().unwrap_or(0);
    let pages_compacted = nums.get(6).copied().unwrap_or(0);
    let compression_ratio = if compr > 0 {
        (orig as f64) / (compr as f64)
    } else {
        1.0
    };
    Some(ZramStats {
        device: "zram0".into(),
        orig_data_size_bytes: orig,
        compr_data_size_bytes: compr,
        mem_used_total_bytes: mem_used_total,
        mem_limit_bytes: mem_limit,
        compression_ratio,
        same_pages,
        pages_compacted,
    })
}

/// Samples key mount points via `rustix::fs::statvfs` enriched with `/proc/mounts` fstype.
#[must_use]
pub fn read_mount_usages() -> Vec<MountUsage> {
    let mut fs_types = std::collections::BTreeMap::<String, String>::new();
    if let Ok(mounts_txt) = fs::read_to_string("/proc/mounts") {
        for line in mounts_txt.lines() {
            let mut cols = line.split_whitespace();
            let _dev = cols.next();
            let Some(mp) = cols.next() else {
                continue;
            };
            let Some(fstype) = cols.next() else {
                continue;
            };
            fs_types.insert(mp.to_owned(), fstype.to_owned());
        }
    }

    let targets = ["/", "/home", "/data", "/tmp"];
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for mp in targets {
        if !Path::new(mp).exists() || !seen.insert(mp) {
            continue;
        }
        let Ok(st) = statvfs(mp) else {
            continue;
        };
        let frsize = if st.f_frsize > 0 {
            st.f_frsize
        } else {
            st.f_bsize
        };
        let total_bytes = st.f_blocks.saturating_mul(frsize);
        let available_bytes = st.f_bavail.saturating_mul(frsize);
        let free_bytes = st.f_bfree.saturating_mul(frsize);
        let used_bytes = total_bytes.saturating_sub(free_bytes);
        let used_pct = if total_bytes > 0 {
            ((used_bytes as f64) / (total_bytes as f64)) * 100.0
        } else {
            0.0
        };
        out.push(MountUsage {
            mount_point: mp.to_owned(),
            fs_type: fs_types
                .get(mp)
                .cloned()
                .unwrap_or_else(|| "unknown".into()),
            total_bytes,
            available_bytes,
            used_bytes,
            used_pct,
        });
    }
    out
}

/// Reads optional GPU telemetry from DRM sysfs (skipping virtual `simple-framebuffer` cards)
/// with a 2s-cached `nvidia-smi` fallback when DRM does not report NVIDIA telemetry.
#[must_use]
pub fn read_gpu_stats() -> Vec<GpuDeviceStats> {
    merge_drm_and_nvidia_gpus(
        read_gpu_stats_at(Path::new("/sys/class/drm")),
        read_nvidia_gpu_stats,
    )
}

const MAX_SYSFS_ENTRIES: usize = 128;
const MAX_SYSFS_VALUE_BYTES: u64 = 128;
const MAX_NVIDIA_SMI_BYTES: usize = 64 * 1024;
const NVIDIA_SMI_TTL: Duration = Duration::from_secs(2);
const NVIDIA_SMI_BINS: [&str; 2] = ["nvidia-smi", "/run/current-system/sw/bin/nvidia-smi"];
const NVIDIA_SMI_ARGS: [&str; 2] = [
    "--query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu",
    "--format=csv,noheader,nounits",
];

type NvidiaCache = (Instant, Vec<GpuDeviceStats>);

/// Reads NVIDIA GPU telemetry via `nvidia-smi`, cached for 2 seconds.
///
/// Tries `"nvidia-smi"` on `PATH` and then `"/run/current-system/sw/bin/nvidia-smi"` for NixOS
/// services, returning `Vec::new()` cleanly when absent or failing.
#[must_use]
pub fn read_nvidia_gpu_stats() -> Vec<GpuDeviceStats> {
    static CACHE: OnceLock<Mutex<Option<NvidiaCache>>> = OnceLock::new();
    let mutex = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
    reuse_or_sample_nvidia(&mut guard, Instant::now(), query_nvidia_smi)
}

fn reuse_or_sample_nvidia(
    cache: &mut Option<NvidiaCache>,
    now: Instant,
    sample: impl FnOnce() -> Vec<GpuDeviceStats>,
) -> Vec<GpuDeviceStats> {
    match cache {
        Some((at, stats)) if now.saturating_duration_since(*at) < NVIDIA_SMI_TTL => stats.clone(),
        _ => cache.insert((now, sample())).1.clone(),
    }
}

fn query_nvidia_smi() -> Vec<GpuDeviceStats> {
    for bin in NVIDIA_SMI_BINS {
        let Ok(output) = Command::new(bin)
            .args(NVIDIA_SMI_ARGS)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if output.status.success() && output.stdout.len() <= MAX_NVIDIA_SMI_BYTES {
            let text = String::from_utf8_lossy(&output.stdout);
            return parse_nvidia_smi_csv(&text);
        }
        return Vec::new();
    }
    Vec::new()
}

/// Parses `nvidia-smi --query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits`.
#[must_use]
pub fn parse_nvidia_smi_csv(stdout: &str) -> Vec<GpuDeviceStats> {
    const MIB_BYTES: u64 = 1024 * 1024;
    let normalize_zero = |v: f64| if v == 0.0 { 0.0 } else { v };
    let parse_mib = |raw: &str| {
        raw.trim()
            .parse::<u64>()
            .ok()
            .and_then(|mib| mib.checked_mul(MIB_BYTES))
    };
    let parse_busy = |raw: &str| {
        raw.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
            .map(normalize_zero)
    };
    let parse_temp = |raw: &str| {
        raw.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(normalize_zero)
    };

    let mut out = Vec::new();
    for line in stdout.lines() {
        if out.len() >= MAX_SYSFS_ENTRIES {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((idx_raw, rest)) = trimmed.split_once(',') else {
            continue;
        };
        let Ok(idx) = idx_raw.trim().parse::<u32>() else {
            continue;
        };
        let mut tail = rest.rsplitn(5, ',');
        let (
            Some(temp_raw),
            Some(mem_total_raw),
            Some(mem_used_raw),
            Some(busy_raw),
            Some(name_raw),
        ) = (
            tail.next(),
            tail.next(),
            tail.next(),
            tail.next(),
            tail.next(),
        )
        else {
            continue;
        };
        if name_raw.trim().is_empty() {
            continue;
        }
        out.push(GpuDeviceStats {
            card: format!("nvidia{idx}"),
            vendor: "nvidia".into(),
            vram_used_bytes: parse_mib(mem_used_raw),
            vram_total_bytes: parse_mib(mem_total_raw),
            busy_pct: parse_busy(busy_raw),
            temperature_c: parse_temp(temp_raw),
        });
    }
    out
}

fn is_nvidia_vendor(vendor: &str) -> bool {
    vendor.eq_ignore_ascii_case("0x10de") || vendor.eq_ignore_ascii_case("nvidia")
}

fn has_gpu_telemetry(g: &GpuDeviceStats) -> bool {
    g.busy_pct.is_some()
        || g.vram_used_bytes.is_some()
        || g.vram_total_bytes.is_some()
        || g.temperature_c.is_some()
}

fn merge_drm_and_nvidia_gpus(
    mut gpus: Vec<GpuDeviceStats>,
    query_nvidia: impl FnOnce() -> Vec<GpuDeviceStats>,
) -> Vec<GpuDeviceStats> {
    if gpus
        .iter()
        .any(|g| is_nvidia_vendor(&g.vendor) && has_gpu_telemetry(g))
    {
        return gpus;
    }
    let nvidia = query_nvidia();
    if !nvidia.is_empty() {
        // Drop telemetry-empty NVIDIA DRM stubs (e.g. nvidia-drm exposing only vendor=0x10de)
        // so discrete NVIDIA cards are neither masked nor double-counted.
        gpus.retain(|g| !(is_nvidia_vendor(&g.vendor) && !has_gpu_telemetry(g)));
        gpus.extend(nvidia);
    }
    gpus
}

// Fail closed when the enumeration itself exceeds the bound, so directory
// iteration order cannot select a different subset of devices or sensors.
fn bounded_entries(dir: &Path) -> Option<Vec<std::path::PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if paths.len() == MAX_SYSFS_ENTRIES {
            return None;
        }
        paths.push(entry.path());
    }
    paths.sort();
    Some(paths)
}

fn bounded_sysfs_text(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_SYSFS_VALUE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_SYSFS_VALUE_BYTES as usize {
        return None;
    }
    String::from_utf8(bytes)
        .ok()
        .map(|text| text.trim().to_owned())
}

fn indexed_name(path: &Path, prefix: &str) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix(prefix))
        .is_some_and(|suffix| {
            !suffix.is_empty() && suffix.len() <= 10 && suffix.bytes().all(|b| b.is_ascii_digit())
        })
}

fn amdgpu_temperature(device: &Path) -> Option<f64> {
    let entries = bounded_entries(&device.join("hwmon"))?;
    let mut found = None;
    for path in entries.into_iter().filter(|p| indexed_name(p, "hwmon")) {
        if bounded_sysfs_text(&path.join("name")).as_deref() != Some("amdgpu") {
            continue;
        }
        // Multiple matching sensors are ambiguous; do not choose by iteration order.
        if found.is_some() {
            return None;
        }
        found = Some(path);
    }
    let sensor = found?;
    let fault = sensor.join("temp1_fault");
    if fault.try_exists().ok()? && bounded_sysfs_text(&fault).as_deref() != Some("0") {
        return None;
    }
    let millidegrees = bounded_sysfs_text(&sensor.join("temp1_input"))?
        .parse::<i64>()
        .ok()?;
    Some(millidegrees as f64 / 1000.0)
}

fn read_gpu_stats_at(drm: &Path) -> Vec<GpuDeviceStats> {
    let Some(entries) = bounded_entries(drm) else {
        return Vec::new();
    };
    let mut gpus = Vec::new();
    for path in entries.into_iter().filter(|p| indexed_name(p, "card")) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let dev = path.join("device");
        if !dev.exists() {
            continue;
        }
        if fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n == "simple-framebuffer"))
            .unwrap_or(false)
        {
            continue;
        }
        let vendor = bounded_sysfs_text(&dev.join("vendor")).unwrap_or_else(|| "unknown".into());
        let vram_used_bytes =
            bounded_sysfs_text(&dev.join("mem_info_vram_used")).and_then(|s| s.parse().ok());
        let vram_total_bytes =
            bounded_sysfs_text(&dev.join("mem_info_vram_total")).and_then(|s| s.parse().ok());
        let busy_pct = bounded_sysfs_text(&dev.join("gpu_busy_percent"))
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        gpus.push(GpuDeviceStats {
            card: name.into(),
            vendor,
            vram_used_bytes,
            vram_total_bytes,
            busy_pct,
            temperature_c: amdgpu_temperature(&dev),
        });
    }
    gpus
}

/// Resolves which monitored mount point owns `path`.
#[must_use]
pub fn resolve_mount_point(path: &Path, mounts: &[MountUsage]) -> String {
    let path_str = path.to_string_lossy();
    let mut best = "/".to_owned();
    let mut best_len = 1usize;
    for m in mounts {
        let mp = m.mount_point.as_str();
        if (path_str == mp || (mp != "/" && path_str.starts_with(&format!("{mp}/"))))
            && mp.len() >= best_len
        {
            best = mp.to_owned();
            best_len = mp.len();
        }
    }
    best
}

#[cfg(test)]
mod gpu_sensor_tests {
    use super::*;

    #[test]
    fn work_counters_split_busy_from_idle_and_skip_stacked_disks() {
        let stat = "cpu  10 1 5 80 4 2 3 1 7 0\ncpu0 1 0\ncpu1 1 0\nintr 9\n";
        let work = parse_cpu_ticks(stat);
        assert_eq!(
            (work.cpus, work.cpu_busy_ticks, work.cpu_total_ticks),
            (2, 22, 106)
        );
        let disks = "259 0 nvme0n1 9 0 100 1 9 0 50 1 0\n259 1 nvme0n1p1 9 0 100 1 9 0 50 1 0\n253 0 dm-0 9 0 100 1 9 0 50 1 0\nshort line\n";
        assert_eq!(
            sum_disk_bytes(disks, |name| name == "nvme0n1"),
            (51_200, 25_600)
        );
    }

    #[test]
    fn bounded_amdgpu_temperature_reports_only_qualified_values() {
        let root = tempfile::tempdir_in(std::env::var_os("TMPDIR").expect("disk TMPDIR")).unwrap();
        let dev = root.path().join("card0/device");
        let hw = dev.join("hwmon/hwmon7");
        fs::create_dir_all(&hw).unwrap();
        fs::write(dev.join("vendor"), "0x1002\n").unwrap();
        fs::write(dev.join("mem_info_vram_used"), "123\n").unwrap();
        fs::write(dev.join("gpu_busy_percent"), "42\n").unwrap();
        fs::write(hw.join("name"), "amdgpu\n").unwrap();
        let read = || read_gpu_stats_at(root.path()).pop().unwrap();
        assert_eq!(read().temperature_c, None);
        fs::write(hw.join("temp1_input"), "0\n").unwrap();
        assert_eq!(read().temperature_c, Some(0.0));
        assert_eq!(read().vram_used_bytes, Some(123));
        assert_eq!(read().busy_pct, Some(42.0));
        fs::write(hw.join("temp1_input"), "47500\n").unwrap();
        assert_eq!(read().temperature_c, Some(47.5));
        fs::write(hw.join("temp1_fault"), "1\n").unwrap();
        assert_eq!(read().temperature_c, None);
        fs::write(hw.join("temp1_fault"), "0\n").unwrap();
        fs::write(hw.join("temp1_input"), "oops\n").unwrap();
        assert_eq!(read().temperature_c, None);
        fs::write(hw.join("temp1_input"), "1".repeat(129)).unwrap();
        assert_eq!(read().temperature_c, None);
        fs::write(hw.join("name"), "other\n").unwrap();
        fs::write(hw.join("temp1_input"), "20000\n").unwrap();
        assert_eq!(read().temperature_c, None);
    }

    #[test]
    fn directory_overflow_and_ambiguous_sensors_fail_closed() {
        let root = tempfile::tempdir_in(std::env::var_os("TMPDIR").expect("disk TMPDIR")).unwrap();
        let hw = root.path().join("card0/device/hwmon");
        for i in 0..2 {
            let sensor = hw.join(format!("hwmon{i}"));
            fs::create_dir_all(&sensor).unwrap();
            fs::write(sensor.join("name"), "amdgpu").unwrap();
            fs::write(sensor.join("temp1_input"), "1000").unwrap();
        }
        assert_eq!(read_gpu_stats_at(root.path())[0].temperature_c, None);
        for i in 0..=MAX_SYSFS_ENTRIES {
            fs::write(root.path().join(format!("extra{i}")), "").unwrap();
        }
        assert!(read_gpu_stats_at(root.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn simple_framebuffer_drm_card_is_skipped_without_affecting_real_cards() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir_in(std::env::var_os("TMPDIR").expect("disk TMPDIR")).unwrap();
        let fb_dev = root.path().join("card0/device");
        fs::create_dir_all(&fb_dev).unwrap();
        symlink(
            "/sys/bus/platform/drivers/simple-framebuffer",
            fb_dev.join("driver"),
        )
        .unwrap();

        let real_dev = root.path().join("card1/device");
        fs::create_dir_all(&real_dev).unwrap();
        symlink("/sys/bus/pci/drivers/amdgpu", real_dev.join("driver")).unwrap();
        fs::write(real_dev.join("vendor"), "0x1002\n").unwrap();
        fs::write(real_dev.join("gpu_busy_percent"), "17\n").unwrap();

        let cards = read_gpu_stats_at(root.path());
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].card, "card1");
        assert_eq!(cards[0].vendor, "0x1002");
        assert_eq!(cards[0].busy_pct, Some(17.0));
    }

    #[test]
    fn parse_nvidia_smi_csv_handles_rtx3050ti_na_multigpu_and_malformed_lines() {
        let csv = "\
0, NVIDIA GeForce RTX 3050 Ti Laptop GPU, 0, 0, 4096, 53.28
1, NVIDIA A100-SXM4-80GB, [N/A], 2048, N/A, [N/A]
2, NVIDIA L4, 105, -1, 18446744073709551615, NaN
3, NVIDIA T4, NaN, 512, 15360, inf
not-an-index, Bad Row, 10, 10, 10, 40
4, , 10, 10, 10, 40
5, Short Row, 10, 20
";
        let parsed = parse_nvidia_smi_csv(csv);
        assert_eq!(parsed.len(), 4);

        assert_eq!(
            parsed[0],
            GpuDeviceStats {
                card: "nvidia0".into(),
                vendor: "nvidia".into(),
                vram_used_bytes: Some(0),
                vram_total_bytes: Some(4096 * 1024 * 1024),
                busy_pct: Some(0.0),
                temperature_c: Some(53.28),
            }
        );
        assert_eq!(
            parsed[1],
            GpuDeviceStats {
                card: "nvidia1".into(),
                vendor: "nvidia".into(),
                vram_used_bytes: Some(2048 * 1024 * 1024),
                vram_total_bytes: None,
                busy_pct: None,
                temperature_c: None,
            }
        );
        assert_eq!(
            parsed[2],
            GpuDeviceStats {
                card: "nvidia2".into(),
                vendor: "nvidia".into(),
                vram_used_bytes: None,
                vram_total_bytes: None,
                busy_pct: None,
                temperature_c: None,
            }
        );
        assert_eq!(
            parsed[3],
            GpuDeviceStats {
                card: "nvidia3".into(),
                vendor: "nvidia".into(),
                vram_used_bytes: Some(512 * 1024 * 1024),
                vram_total_bytes: Some(15360 * 1024 * 1024),
                busy_pct: None,
                temperature_c: None,
            }
        );
    }

    #[test]
    fn nvidia_cache_and_drm_merge_prevent_duplicate_discrete_cards() {
        let start = Instant::now();
        let mut cache = None;
        let sample = |card: &str| {
            vec![GpuDeviceStats {
                card: card.into(),
                vendor: "nvidia".into(),
                busy_pct: Some(33.0),
                ..GpuDeviceStats::default()
            }]
        };
        let mut calls = 0usize;
        let first = reuse_or_sample_nvidia(&mut cache, start, || {
            calls += 1;
            sample("nvidia0")
        });
        let cached = reuse_or_sample_nvidia(&mut cache, start + Duration::from_secs(1), || {
            calls += 1;
            sample("nvidia1")
        });
        let expired = reuse_or_sample_nvidia(&mut cache, start + NVIDIA_SMI_TTL, || {
            calls += 1;
            sample("nvidia1")
        });
        assert_eq!(calls, 2);
        assert_eq!(first[0].card, "nvidia0");
        assert_eq!(cached[0].card, "nvidia0");
        assert_eq!(expired[0].card, "nvidia1");

        // DRM stub card (vendor=0x10de, no readings) is replaced by nvidia-smi telemetry, while AMD iGPU stays.
        let drm = vec![
            GpuDeviceStats {
                card: "card1".into(),
                vendor: "0x1002".into(),
                busy_pct: Some(5.0),
                ..GpuDeviceStats::default()
            },
            GpuDeviceStats {
                card: "card2".into(),
                vendor: "0x10de".into(),
                ..GpuDeviceStats::default()
            },
        ];
        let merged = merge_drm_and_nvidia_gpus(drm.clone(), || sample("nvidia0"));
        assert_eq!(merged.len(), 2);
        assert_eq!(
            (merged[0].card.as_str(), merged[1].card.as_str()),
            ("card1", "nvidia0")
        );

        // If DRM already reports NVIDIA telemetry, nvidia-smi is not called.
        let drm_with_nv = vec![GpuDeviceStats {
            card: "card0".into(),
            vendor: "0x10de".into(),
            busy_pct: Some(12.0),
            ..GpuDeviceStats::default()
        }];
        let kept = merge_drm_and_nvidia_gpus(drm_with_nv, || panic!("must not query nvidia-smi"));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].card, "card0");
    }
}
