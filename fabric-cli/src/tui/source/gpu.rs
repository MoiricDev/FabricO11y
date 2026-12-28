//! NVIDIA readings from one long-running `nvidia-smi` query.
//!
//! `nvidia-smi` reads `power.draw` from `nvmlDeviceGetPowerUsage`. Linking NVML
//! directly would need `unsafe`, which this crate forbids. The device is left
//! alone while the kernel has it powered down.

use super::{SourcePaths, list, read_text};
use fabric_core::flight_deck::{FlightDeckSample, GpuSample};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const QUERY: &str = "--query-gpu=name,clocks.sm,clocks.mem,utilization.gpu,temperature.gpu,\
power.draw,memory.used,memory.total,pcie.link.gen.current,pcie.link.width.current,\
clocks_event_reasons.active";
/// Oldest `nvidia-smi` line still shown as current.
const FRESH: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(30);
const FIRST_LINE_WAIT: Duration = Duration::from_secs(3);
const NVIDIA_VENDOR: &str = "0x10de";

type Latest = Arc<Mutex<Option<(Instant, GpuSample)>>>;

pub(super) struct GpuReader {
    pci_devices: PathBuf,
    program: Option<PathBuf>,
    child: Option<Child>,
    started: Option<Instant>,
    latest: Latest,
}

impl GpuReader {
    pub(super) fn new(paths: &SourcePaths) -> Self {
        Self {
            pci_devices: paths.sys.join("bus/pci/devices"),
            program: paths.nvidia_smi.clone().or_else(find_nvidia_smi),
            child: None,
            started: None,
            latest: Latest::default(),
        }
    }

    pub(super) fn read_into(&mut self, sample: &mut FlightDeckSample, at: Instant) {
        let device = self.device();
        let bar1_mib = device.as_ref().and_then(|dir| bar1_mib(dir));
        let asleep = device
            .as_ref()
            .and_then(|dir| read_text(&dir.join("power/runtime_status")))
            .is_some_and(|status| status == "suspended");
        if asleep {
            self.stop();
            sample.gpu = Some(GpuSample {
                asleep,
                bar1_mib,
                ..GpuSample::default()
            });
            return;
        }
        match self.query(at) {
            Ok(gpu) => sample.gpu = Some(GpuSample { bar1_mib, ..gpu }),
            Err(reason) => sample.gpu_unavailable = Some(reason.into()),
        }
    }

    /// First NVIDIA display controller on the PCI bus.
    fn device(&self) -> Option<PathBuf> {
        list(&self.pci_devices).into_iter().find(|dir| {
            read_text(&dir.join("vendor")).as_deref() == Some(NVIDIA_VENDOR)
                && read_text(&dir.join("class")).is_some_and(|class| class.starts_with("0x03"))
        })
    }

    fn query(&mut self, at: Instant) -> Result<GpuSample, &'static str> {
        let program = self.program.clone().ok_or("nvidia-smi was not found")?;
        if let Some(child) = &mut self.child
            && !matches!(child.try_wait(), Ok(None))
        {
            self.child = None;
        }
        if self.child.is_none() {
            if self
                .started
                .is_some_and(|started| at.duration_since(started) < RETRY)
            {
                return Err("nvidia-smi stopped");
            }
            self.started = Some(at);
            self.start(&program).ok_or("nvidia-smi can't be started")?;
        }
        self.fresh().ok_or("nvidia-smi gave no recent reading")
    }

    /// Starts the query and waits briefly for its first line.
    fn start(&mut self, program: &Path) -> Option<()> {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let period = format!("--loop-ms={}", super::SAMPLE_PERIOD.as_millis());
        let mut child = Command::new(program)
            .args([QUERY, "--format=csv,noheader,nounits", "--id=0", &period])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        self.child = Some(child);
        let latest = Arc::clone(&self.latest);
        std::thread::spawn(move || {
            let mut lines = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                match lines.by_ref().take(4_096).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                let gpu = parse_nvidia_smi_line(&String::from_utf8_lossy(&line));
                if let Some(gpu) = gpu {
                    *latest.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some((Instant::now(), gpu));
                }
            }
        });
        let deadline = Instant::now() + FIRST_LINE_WAIT;
        while self.fresh().is_none() && Instant::now() < deadline {
            if !matches!(self.child.as_mut()?.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(())
    }

    fn fresh(&self) -> Option<GpuSample> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|(at, _)| at.elapsed() <= FRESH)
            .map(|(_, gpu)| gpu.clone())
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.started = None;
    }
}

impl Drop for GpuReader {
    fn drop(&mut self) {
        self.stop();
    }
}

fn find_nvidia_smi() -> Option<PathBuf> {
    let search = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&search)
        .chain(["/run/current-system/sw/bin".into(), "/usr/bin".into()])
        .map(|dir| dir.join("nvidia-smi"))
        .find(|path| path.is_file())
}

/// Size of BAR1, the CPU's window into VRAM, from the PCI resource table.
fn bar1_mib(device: &Path) -> Option<u64> {
    let table = read_text(&device.join("resource"))?;
    let mut row = table.lines().nth(1)?.split_whitespace();
    let mut address = || u64::from_str_radix(row.next()?.strip_prefix("0x")?, 16).ok();
    let (start, end) = (address()?, address()?);
    (end > start).then(|| (end - start + 1) / (1024 * 1024))
}

/// Parses one line of the query above. `[N/A]` and similar become `None`.
#[must_use]
pub fn parse_nvidia_smi_line(line: &str) -> Option<GpuSample> {
    let cells: Vec<&str> = line.trim().split(',').map(str::trim).collect();
    let [
        name,
        sm,
        mem,
        util,
        temp,
        power,
        used,
        total,
        pcie_gen,
        width,
        events,
    ] = cells.as_slice()
    else {
        return None;
    };
    let milliwatts = power
        .parse::<f64>()
        .ok()
        .filter(|watts| (0.0..100_000.0).contains(watts))
        .map(|watts| (watts * 1_000.0).round() as u32);
    Some(GpuSample {
        name: (!name.is_empty()).then(|| (*name).to_owned()),
        asleep: false,
        sm_clock_mhz: sm.parse().ok(),
        mem_clock_mhz: mem.parse().ok(),
        util_pct: util.parse().ok(),
        temp_c: temp.parse().ok(),
        power_mw: milliwatts,
        vram_used_mib: used.parse().ok(),
        vram_total_mib: total.parse().ok(),
        pcie_gen: pcie_gen.parse().ok(),
        pcie_width: width.parse().ok(),
        clock_event_bits: events
            .strip_prefix("0x")
            .and_then(|hex| u64::from_str_radix(hex, 16).ok()),
        bar1_mib: None,
    })
}
