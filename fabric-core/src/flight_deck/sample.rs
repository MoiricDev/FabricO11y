//! Raw readings handed to the flight deck projector. `None` means "not read".

use super::SIGNAL_FRESH_MS;
use crate::observability::ChangeAnnotation;
use serde::Serialize;
use std::collections::BTreeMap;

/// Everything one sampling pass managed to read.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FlightDeckSample {
    pub now_unix_ms: i64,
    /// Set only by the source behind `--demo`.
    pub demo: bool,
    pub hostname: Option<String>,
    pub gpu: Option<GpuSample>,
    /// Why `gpu` is missing, in words for the operator.
    pub gpu_unavailable: Option<String>,
    pub cpu: CpuSample,
    pub memory: MemorySample,
    pub disks: Vec<DiskSample>,
    pub mounts: Vec<MountSample>,
    pub network: NetworkSample,
    pub collector: CollectorSample,
    pub signals: SignalSet,
    pub history: HistorySample,
    pub energy: EnergySample,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct GpuSample {
    pub name: Option<String>,
    /// The kernel has powered the device down, so it was deliberately not queried.
    pub asleep: bool,
    pub sm_clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub util_pct: Option<u32>,
    pub temp_c: Option<u32>,
    pub power_mw: Option<u32>,
    pub vram_used_mib: Option<u64>,
    pub vram_total_mib: Option<u64>,
    pub pcie_gen: Option<u32>,
    pub pcie_width: Option<u32>,
    /// NVML clock event reason bits.
    pub clock_event_bits: Option<u64>,
    pub bar1_mib: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CpuSample {
    pub rapl_mw: Option<u32>,
    pub driver: Option<String>,
    /// Energy performance preference, as written in sysfs.
    pub epp: Option<String>,
    pub util_bps: Option<u32>,
    pub temp_c: Option<u32>,
    pub cores: Vec<CoreSample>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CoreSample {
    pub id: u32,
    pub util_bps: Option<u32>,
    pub freq_mhz: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MemorySample {
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub swap_used_bytes: Option<u64>,
    pub zram_orig_bytes: Option<u64>,
    pub zram_compr_bytes: Option<u64>,
    pub psi: Option<PsiSample>,
}

/// Linux pressure stall `some` averages in basis points.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct PsiSample {
    pub cpu_avg10_bps: u32,
    pub cpu_avg60_bps: u32,
    pub memory_avg10_bps: u32,
    pub memory_avg60_bps: u32,
    pub io_avg10_bps: u32,
    pub io_avg60_bps: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiskSample {
    pub name: String,
    pub model: Option<String>,
    pub read_bytes_per_s: Option<u64>,
    pub write_bytes_per_s: Option<u64>,
    pub read_iops: Option<u64>,
    pub write_iops: Option<u64>,
    /// Mean write rate over `window_s`, which smooths out single flushes.
    pub window_write_bytes_per_s: Option<u64>,
    pub window_s: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MountSample {
    pub path: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Wired,
    Mesh,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkSample {
    pub name: String,
    pub kind: LinkKind,
    pub up: bool,
    pub speed_mbps: Option<u32>,
    pub rx_bytes_per_s: Option<u64>,
    pub tx_bytes_per_s: Option<u64>,
}

/// Where the inference endpoint was seen listening.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BindObservation {
    #[default]
    Unread,
    NotListening,
    Loopback,
    AuthenticatedMesh,
    /// Listening on a wildcard, LAN or public address.
    Exposed,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NetworkSample {
    pub links: Vec<LinkSample>,
    pub bind: BindObservation,
    /// Whether anything listens on the loopback end of the Spindle tunnel.
    pub tunnel_up: Option<bool>,
}

/// Outcome of reading the collector's `live_state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveStateStatus {
    #[default]
    Missing,
    Unreadable(String),
    Read {
        updated_at_unix_ms: i64,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpindleStatus {
    #[default]
    Unreachable,
    /// The collector answered but has no live cursor to offer.
    Off(String),
    Live {
        observed_through: u64,
        records_per_min: Option<u64>,
        /// Reason the cursor reported a gap since the previous page.
        gap: Option<String>,
    },
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CollectorSample {
    pub data_dir: String,
    pub heartbeat_unix_s: Option<i64>,
    pub live_state: LiveStateStatus,
    pub spindle: SpindleStatus,
    pub rss_bytes: Option<u64>,
    pub open_fds: Option<u32>,
    pub dropped_events: Option<u64>,
    pub shedding: Option<bool>,
    /// Write rate charged to the collector's own cgroup slice.
    pub write_bytes_per_s: Option<u64>,
    pub olap_bytes: Option<u64>,
    pub olap_files: Option<u64>,
    /// The collector saw an Acumen process.
    pub acumen_running: bool,
    pub writers: Vec<WriterSample>,
    pub changes: Vec<ChangeAnnotation>,
}

/// Disk writes attributed to one cgroup slice.
#[derive(Debug, Clone, Default, Serialize)]
pub struct WriterSample {
    pub name: String,
    pub write_bytes_per_s: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum SignalValue {
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SignalReading {
    pub value: SignalValue,
    pub at_unix_ms: i64,
}

/// Latest Spindle reading per canonical signal key.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(transparent)]
pub struct SignalSet(BTreeMap<String, SignalReading>);

impl SignalSet {
    /// Keeps the newer of the stored and offered readings (`O(log K)`).
    pub fn record(&mut self, key: &str, value: SignalValue, at_unix_ms: i64) {
        if matches!(value, SignalValue::Number(n) if !n.is_finite())
            || self
                .0
                .get(key)
                .is_some_and(|old| old.at_unix_ms > at_unix_ms)
        {
            return;
        }
        self.0
            .insert(key.to_owned(), SignalReading { value, at_unix_ms });
    }

    /// Drops readings too old to be shown as current (`O(K)`).
    pub fn retain_fresh(&mut self, now_unix_ms: i64) {
        self.0
            .retain(|_, r| now_unix_ms.saturating_sub(r.at_unix_ms) <= SIGNAL_FRESH_MS);
    }

    fn fresh(&self, key: &str, now_unix_ms: i64) -> Option<&SignalValue> {
        self.0
            .get(key)
            .filter(|r| now_unix_ms.saturating_sub(r.at_unix_ms) <= SIGNAL_FRESH_MS)
            .map(|r| &r.value)
    }

    #[must_use]
    pub fn number(&self, key: &str, now_unix_ms: i64) -> Option<f64> {
        match self.fresh(key, now_unix_ms)? {
            SignalValue::Number(n) => Some(*n),
            SignalValue::Text(s) => s.trim().parse().ok().filter(|n: &f64| n.is_finite()),
        }
    }

    /// A non-negative reading rounded to the nearest integer.
    #[must_use]
    pub fn count(&self, key: &str, now_unix_ms: i64) -> Option<u64> {
        self.number(key, now_unix_ms)
            .filter(|n| *n >= 0.0)
            .map(|n| n.round() as u64)
    }

    #[must_use]
    pub fn text(&self, key: &str, now_unix_ms: i64) -> Option<String> {
        match self.fresh(key, now_unix_ms)? {
            SignalValue::Text(s) => Some(s.clone()),
            SignalValue::Number(n) => Some(n.to_string()),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &SignalReading)> {
        self.0.iter()
    }
}

/// Short in-memory trends, oldest first.
#[derive(Debug, Clone, Default, Serialize)]
pub struct HistorySample {
    pub step_s: u32,
    pub total_mw: Vec<u64>,
    pub vram_used_mib: Vec<u64>,
    pub nvme_write_bytes_per_s: Vec<u64>,
    pub gpu_util_pct: Vec<u64>,
}

/// Energy integrated from power samples since the deck started.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct EnergySample {
    pub gpu_uj: u64,
    pub cpu_uj: u64,
    pub elapsed_s: u64,
}
