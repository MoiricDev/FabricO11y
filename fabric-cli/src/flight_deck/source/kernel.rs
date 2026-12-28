//! CPU, memory, disk and network readings from sysfs and procfs.

use super::rates::Counter;
use super::sockets::{TUNNEL_PORT, bind_scope, listener};
use super::{SourcePaths, file_name, list, read_number, read_text};
use fabric_collect::host::{
    read_hostname, read_memory_snapshot, read_mount_usages, read_psi_metrics,
};
use fabric_core::PsiResource;
use fabric_core::flight_deck::{
    BindObservation, CoreSample, CpuSample, DiskSample, FlightDeckSample, LinkKind, LinkSample,
    MemorySample, MountSample, NetworkSample, PsiSample,
};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Window of the idle write watch. It spans several flushes.
const WRITE_WINDOW: Duration = Duration::from_secs(60);
const SECTOR_BYTES: u64 = 512;
pub(super) struct KernelReader {
    sys: PathBuf,
    proc: PathBuf,
    rapl: Counter,
    cpu_ticks: BTreeMap<String, (u64, u64)>,
    counters: BTreeMap<String, Counter>,
    parked: bool,
}

impl KernelReader {
    pub(super) fn new(paths: &SourcePaths) -> Self {
        Self {
            sys: paths.sys.clone(),
            proc: paths.proc.clone(),
            rapl: Counter::new(WRITE_WINDOW),
            cpu_ticks: BTreeMap::new(),
            counters: BTreeMap::new(),
            parked: false,
        }
    }

    pub(super) fn read_into(&mut self, sample: &mut FlightDeckSample, at: Instant) {
        let parked = sample
            .gpu
            .as_ref()
            .is_some_and(|gpu| gpu.asleep || gpu.vram_used_mib == Some(0));
        if parked && !self.parked {
            // Writes made while serving must not count against the idle period.
            self.counters
                .iter_mut()
                .filter(|(key, _)| key.starts_with("disk-write "))
                .for_each(|(_, counter)| counter.clear());
        }
        self.parked = parked;
        sample.hostname = Some(read_hostname());
        sample.cpu = self.cpu(at);
        sample.memory = self.memory();
        sample.disks = self.disks(at);
        sample.mounts = read_mount_usages()
            .into_iter()
            .map(|mount| MountSample {
                path: mount.mount_point,
                used_bytes: mount.used_bytes,
                total_bytes: mount.total_bytes,
            })
            .collect();
        sample.network = self.network(at);
    }

    fn count(&mut self, key: String, at: Instant, value: Option<u64>) -> Option<&Counter> {
        let counter = self
            .counters
            .entry(key)
            .or_insert_with(|| Counter::new(WRITE_WINDOW));
        counter.push(at, value?);
        Some(counter)
    }

    fn rate(&mut self, key: String, at: Instant, value: Option<u64>) -> Option<u64> {
        self.count(key, at, value)?.rate()
    }

    fn cpu(&mut self, at: Instant) -> CpuSample {
        if let Some(uj) = read_number(&self.sys.join("class/powercap/intel-rapl:0/energy_uj")) {
            // The counter wraps about every hour. Counter drops that one interval.
            self.rapl.push(at, uj);
        } else {
            self.rapl.clear();
        }
        let cpu_dir = self.sys.join("devices/system/cpu");
        let policy = cpu_dir.join("cpu0/cpufreq");
        let stat = read_text(&self.proc.join("stat")).unwrap_or_default();
        let mut util_bps = None;
        let mut cores = Vec::new();
        for (name, busy, total) in stat.lines().filter_map(cpu_ticks) {
            let used = self
                .cpu_ticks
                .insert(name.to_owned(), (busy, total))
                .and_then(|(busy_before, total_before)| {
                    let total = total.checked_sub(total_before).filter(|t| *t > 0)?;
                    let share = busy.saturating_sub(busy_before) * 10_000 / total;
                    Some(share.min(10_000) as u32)
                });
            match name.strip_prefix("cpu").and_then(|id| id.parse().ok()) {
                Some(id) => cores.push(CoreSample {
                    id,
                    util_bps: used,
                    freq_mhz: read_number::<u32>(
                        &cpu_dir.join(name).join("cpufreq/scaling_cur_freq"),
                    )
                    .map(|khz| khz / 1_000),
                }),
                None => util_bps = used,
            }
        }
        CpuSample {
            // Microjoules per second are microwatts.
            rapl_mw: self.rapl.rate().map(|uw| (uw / 1_000) as u32),
            driver: read_text(&policy.join("scaling_driver")),
            epp: self.preference(&cpu_dir, &cores),
            util_bps,
            temp_c: self.cpu_temp(),
            cores,
        }
    }

    /// The energy preference shared by every core, or `mixed`.
    fn preference(&self, cpu_dir: &Path, cores: &[CoreSample]) -> Option<String> {
        let mut found = cores.iter().filter_map(|core| {
            let policy = cpu_dir.join(format!("cpu{}/cpufreq", core.id));
            read_text(&policy.join("energy_performance_preference"))
        });
        let first = found.next()?;
        Some(if found.all(|other| other == first) {
            first
        } else {
            "mixed".into()
        })
    }

    fn cpu_temp(&self) -> Option<u32> {
        let sensor = list(&self.sys.join("class/hwmon"))
            .into_iter()
            .find(|dir| {
                read_text(&dir.join("name")).is_some_and(|name| {
                    matches!(name.as_str(), "k10temp" | "zenpower" | "coretemp")
                })
            })?;
        read_number::<u32>(&sensor.join("temp1_input")).map(|millidegrees| millidegrees / 1_000)
    }

    fn memory(&self) -> MemorySample {
        let memory = read_memory_snapshot();
        let known = memory.mem_total_bytes > 0;
        let bps = |psi: f64| (psi * 100.0).round() as u32;
        let pair = |psi: &PsiResource| (bps(psi.avg10), bps(psi.avg60));
        // The shared reader reports zeros for a kernel without PSI.
        let psi = self.proc.join("pressure/cpu").exists().then(|| {
            let psi = read_psi_metrics();
            let (cpu, memory, io) = (
                pair(&psi.cpu_some),
                pair(&psi.memory_some),
                pair(&psi.io_some),
            );
            PsiSample {
                cpu_avg10_bps: cpu.0,
                cpu_avg60_bps: cpu.1,
                memory_avg10_bps: memory.0,
                memory_avg60_bps: memory.1,
                io_avg10_bps: io.0,
                io_avg60_bps: io.1,
            }
        });
        MemorySample {
            total_bytes: known.then_some(memory.mem_total_bytes),
            available_bytes: known.then_some(memory.mem_available_bytes),
            swap_total_bytes: known.then_some(memory.swap_total_bytes),
            swap_used_bytes: known.then_some(memory.swap_used_bytes),
            zram_orig_bytes: memory.zram.as_ref().map(|z| z.orig_data_size_bytes),
            zram_compr_bytes: memory.zram.as_ref().map(|z| z.compr_data_size_bytes),
            psi,
        }
    }

    fn disks(&mut self, at: Instant) -> Vec<DiskSample> {
        let stats = read_text(&self.proc.join("diskstats")).unwrap_or_default();
        let mut disks = Vec::new();
        for dir in list(&self.sys.join("block")) {
            // Partitions, RAM disks and mapped devices would count writes twice.
            let name = file_name(&dir).to_owned();
            if !dir.join("device").exists() {
                continue;
            }
            let Some(row) = stats.lines().find_map(|line| {
                let cells: Vec<&str> = line.split_whitespace().collect();
                (cells.get(2) == Some(&name.as_str())).then_some(cells)
            }) else {
                continue;
            };
            let cell = |index: usize| row.get(index).and_then(|cell| cell.parse::<u64>().ok());
            let bytes = |index: usize| cell(index).map(|sectors| sectors * SECTOR_BYTES);
            let (read, write) = (bytes(5), bytes(9));
            let (reads, writes) = (cell(3), cell(7));
            let written = self.count(format!("disk-write {name}"), at, write);
            let write_bytes_per_s = written.and_then(Counter::rate);
            let mean = written.and_then(Counter::mean);
            disks.push(DiskSample {
                model: read_text(&dir.join("device/model")),
                read_bytes_per_s: self.rate(format!("disk-read {name}"), at, read),
                write_bytes_per_s,
                read_iops: self.rate(format!("disk-reads {name}"), at, reads),
                write_iops: self.rate(format!("disk-writes {name}"), at, writes),
                window_write_bytes_per_s: mean.map(|(rate, _)| rate),
                window_s: mean.map_or(0, |(_, seconds)| seconds),
                name,
            });
        }
        disks
    }

    fn network(&mut self, at: Instant) -> NetworkSample {
        let mut links = Vec::new();
        for dir in list(&self.sys.join("class/net")) {
            let name = file_name(&dir).to_owned();
            let uevent = read_text(&dir.join("uevent")).unwrap_or_default();
            let mesh = uevent.contains("DEVTYPE=wireguard") || name.starts_with("tailscale");
            let kind = if mesh {
                LinkKind::Mesh
            } else if dir.join("device").exists() && !dir.join("wireless").exists() {
                LinkKind::Wired
            } else {
                continue;
            };
            let state = read_text(&dir.join("operstate")).unwrap_or_default();
            let rx = read_number(&dir.join("statistics/rx_bytes"));
            let tx = read_number(&dir.join("statistics/tx_bytes"));
            links.push(LinkSample {
                kind,
                // Tunnels have no carrier to report, so they say "unknown".
                up: state == "up" || (mesh && state == "unknown"),
                speed_mbps: read_number::<i64>(&dir.join("speed"))
                    .and_then(|speed| u32::try_from(speed).ok()),
                rx_bytes_per_s: self.rate(format!("net-rx {name}"), at, rx),
                tx_bytes_per_s: self.rate(format!("net-tx {name}"), at, tx),
                name,
            });
        }
        let tables: Vec<String> = ["net/tcp", "net/tcp6"]
            .iter()
            .filter_map(|table| read_text(&self.proc.join(table)))
            .collect();
        let listeners: Vec<(IpAddr, u16)> = tables
            .iter()
            .flat_map(|table| table.lines().filter_map(listener))
            .collect();
        let readable = !tables.is_empty();
        NetworkSample {
            links,
            bind: if readable {
                bind_scope(&listeners)
            } else {
                BindObservation::Unread
            },
            tunnel_up: readable.then(|| {
                listeners
                    .iter()
                    .any(|(ip, port)| *port == TUNNEL_PORT && ip.is_loopback())
            }),
        }
    }
}

/// Name, busy ticks and total ticks from a `/proc/stat` CPU line.
fn cpu_ticks(line: &str) -> Option<(&str, u64, u64)> {
    let mut cells = line.split_whitespace();
    let name = cells.next().filter(|name| name.starts_with("cpu"))?;
    // Guest time is already part of user time, so only the first eight count.
    let ticks: Vec<u64> = cells.take(8).filter_map(|cell| cell.parse().ok()).collect();
    let total: u64 = ticks.iter().sum();
    let idle = ticks.get(3)? + ticks.get(4)?;
    Some((name, total - idle, total))
}
