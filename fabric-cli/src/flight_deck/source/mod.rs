#![forbid(unsafe_code)]
//! The live, read-only source behind `fabric flight-deck`.
//!
//! Every file is opened read-only and nothing is created. A reading that can't
//! be taken stays empty, and the projector shows it as missing.

mod collector;
mod files;
mod gpu;
mod kernel;
mod rates;
mod sockets;

pub use files::parse_heartbeat;
pub use gpu::parse_nvidia_smi_line;

use fabric_core::flight_deck::{
    EnergySample, FlightDeckSample, HistorySample, TelemetrySourcePort,
};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Time between two samples.
pub const SAMPLE_PERIOD: Duration = Duration::from_secs(2);
const HISTORY_POINTS: usize = 120;

/// Where the live source looks. Tests point it at a directory tree of their own.
#[derive(Debug, Clone)]
pub struct SourcePaths {
    pub data_dir: PathBuf,
    pub sys: PathBuf,
    pub proc: PathBuf,
    /// `nvidia-smi` executable. The usual locations are searched when unset.
    pub nvidia_smi: Option<PathBuf>,
}

impl SourcePaths {
    /// The real host, with the collector's files under `data_dir`.
    #[must_use]
    pub fn host(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_owned(),
            sys: "/sys".into(),
            proc: "/proc".into(),
            nvidia_smi: None,
        }
    }
}

/// Samples the host, the GPU and the collector's files.
pub struct LiveSource {
    gpu: gpu::GpuReader,
    kernel: kernel::KernelReader,
    collector: collector::CollectorReader,
    history: HistorySample,
    energy: EnergySample,
    started: Instant,
    last: Option<Instant>,
}

impl LiveSource {
    #[must_use]
    pub fn new(paths: &SourcePaths) -> Self {
        Self {
            gpu: gpu::GpuReader::new(paths),
            kernel: kernel::KernelReader::new(paths),
            collector: collector::CollectorReader::new(&paths.data_dir),
            history: HistorySample {
                step_s: SAMPLE_PERIOD.as_secs() as u32,
                ..HistorySample::default()
            },
            energy: EnergySample::default(),
            started: Instant::now(),
            last: None,
        }
    }

    /// Integrates power samples. The GPU's own total-energy counter is never
    /// read, because driver 620.85.02 reports it about 81 times too high.
    fn integrate(&mut self, sample: &mut FlightDeckSample, at: Instant) {
        if let Some(last) = self.last.replace(at) {
            let ms = at.duration_since(last).as_millis() as u64;
            // Milliwatts times milliseconds are microjoules.
            let energy = |mw: Option<u32>| u64::from(mw.unwrap_or(0)) * ms;
            self.energy.gpu_uj += energy(sample.gpu.as_ref().and_then(|gpu| gpu.power_mw));
            self.energy.cpu_uj += energy(sample.cpu.rapl_mw);
        }
        self.energy.elapsed_s = self.started.elapsed().as_secs();
        sample.energy = self.energy;
    }

    fn remember(&mut self, sample: &mut FlightDeckSample) {
        let gpu = sample.gpu.as_ref();
        let nvme = sample.disks.iter().find(|d| d.name.starts_with("nvme"));
        let total_mw = match (gpu.and_then(|gpu| gpu.power_mw), sample.cpu.rapl_mw) {
            (Some(gpu), Some(cpu)) => Some(u64::from(gpu) + u64::from(cpu)),
            _ => None,
        };
        push(&mut self.history.total_mw, total_mw);
        push(
            &mut self.history.vram_used_mib,
            gpu.and_then(|gpu| gpu.vram_used_mib),
        );
        push(
            &mut self.history.gpu_util_pct,
            gpu.and_then(|gpu| gpu.util_pct).map(u64::from),
        );
        push(
            &mut self.history.nvme_write_bytes_per_s,
            nvme.and_then(|disk| disk.write_bytes_per_s),
        );
        sample.history = self.history.clone();
    }
}

fn push(series: &mut Vec<u64>, value: Option<u64>) {
    if let Some(value) = value {
        if series.len() == HISTORY_POINTS {
            series.remove(0);
        }
        series.push(value);
    }
}

impl TelemetrySourcePort for LiveSource {
    fn sample(&mut self) -> FlightDeckSample {
        let at = Instant::now();
        let mut sample = FlightDeckSample {
            now_unix_ms: fabric_store::now_unix_ms(),
            ..FlightDeckSample::default()
        };
        self.gpu.read_into(&mut sample, at);
        self.kernel.read_into(&mut sample, at);
        self.collector.read_into(&mut sample, at);
        self.integrate(&mut sample, at);
        self.remember(&mut sample);
        sample
    }
}

/// Reads at most `limit` bytes without following a final symlink, waiting on a
/// FIFO, or (where the kernel allows it) updating the file's access time.
fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    use rustix::fs::OFlags;
    let safe = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let open = |flags: OFlags| {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits() as i32)
            .open(path)
    };
    // Only the owner may ask for NOATIME.
    let file = open(safe | OFlags::NOATIME).or_else(|error| {
        if error.kind() == io::ErrorKind::PermissionDenied {
            open(safe)
        } else {
            Err(error)
        }
    })?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("file is too large"));
    }
    Ok(bytes)
}

/// Trimmed text of a small sysfs or procfs file.
fn read_text(path: &Path) -> Option<String> {
    let bytes = read_bounded(path, 1024 * 1024).ok()?;
    Some(String::from_utf8(bytes).ok()?.trim().to_owned())
}

fn read_number<T: std::str::FromStr>(path: &Path) -> Option<T> {
    read_text(path)?.parse().ok()
}

/// Sorted entries of a directory, or none when it can't be listed.
fn list(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(1_024)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
}
