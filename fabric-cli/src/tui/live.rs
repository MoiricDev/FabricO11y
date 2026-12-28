#![forbid(unsafe_code)]
//! Builds the TUI snapshot from this host's own telemetry.
//!
//! Every value comes from the collector daemon, an on-demand host sample, or stored Parquet. A
//! signal nothing collects is marked `no_data` with the reason; it never gets a placeholder value.

use super::world::{self, Facts, Meter, Rates, Unit, World};
use crate::{facets, fetch_blame, fetch_drift, fetch_snapshot};
use fabric_app::demo_observability_snapshot;
use fabric_collect::{DaemonRequest, DaemonResponse, query_running_daemon};
use fabric_core::facet::{FacetSet, example_facets};
use fabric_core::{
    AgentSessionRecord, AlertSeverity, BlameReport, BlameResource, ChangeAnnotation, DriftReport,
    GpuDeviceStats, HostGpuRow, HostSnapshot, HostWork, LatencyHistogramQuantiles, MetricPoint,
    MountUsage, ObservabilitySnapshot, PanelTelemetry, Perspective, ProcessSample, SERIES_GAP,
    SnapshotSource, StorageLayout, TraceSpanRow, format_rfc3339_ns, sanitize_terminal_text,
};
use fabric_graph::CausalGraph;
use fabric_query::unified::{QueryDomain, UnifiedQuerySpec, execute_unified_query_sync};
use fabric_store::{ObservabilityBusStore, now_unix_ms};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

const WINDOW_MS: i64 = 15 * 60 * 1_000;
/// One bucket per 15 seconds, so a two-second collector fills every bucket.
const SERIES_BUCKETS: usize = 60;
const MAX_HISTORY_ROWS: usize = 2_000;
const MAX_TRACE_SPANS: usize = 500;
/// Spans that fit the Tier 2 waterfall.
const MAX_WATERFALL_SPANS: usize = 24;

const MEM_AVAILABLE: &str = "host.mem.available_bytes";
const MEM_PRESSURE: &str = "host.psi.memory_some_avg10";
const MOUNT_USED: &str = "host.mount.used_bytes";
const SLICE_MEMORY: &str = "cgroup.slice.memory_current_bytes";
const GPU_BUSY: &str = "gpu.busy";
const COLLECT_DURATION: &str = "fabric.collect.duration_ms";
const CPU_BUSY_TICKS: &str = "host.cpu.busy_ticks";
const CPU_TOTAL_TICKS: &str = "host.cpu.total_ticks";
const DISK_READ: &str = "host.disk.read_bytes";
const DISK_WRITTEN: &str = "host.disk.write_bytes";
/// Counters whose rates the home view shows.
const COUNTERS: [&str; 4] = [CPU_BUSY_TICKS, CPU_TOTAL_TICKS, DISK_READ, DISK_WRITTEN];
/// Rates worked out here from pairs of counter points. They are never stored.
const CPU_BUSY: &str = "derived.cpu.busy_pct";
const DISK_RATE: &str = "derived.disk.bytes_per_second";
/// Growth over less time than this says little about where a disk is heading.
const MIN_TREND_MS: i64 = 5 * 60 * 1_000;
/// Disk charts never zoom in further than this, so background noise looks like noise.
const MIN_DISK_SCALE: u64 = 10 << 20;
const HISTORY_METRICS: [&str; 10] = [
    CPU_BUSY_TICKS,
    CPU_TOTAL_TICKS,
    DISK_READ,
    DISK_WRITTEN,
    MEM_AVAILABLE,
    MEM_PRESSURE,
    MOUNT_USED,
    SLICE_MEMORY,
    GPU_BUSY,
    COLLECT_DURATION,
];

/// What the TUI renders: fixed demo values, or this host.
pub enum TuiSource {
    Demo,
    Host(Box<HostSource>),
}

/// Reads this host, keeping the metric window so each refresh asks the daemon only for news.
pub struct HostSource {
    /// Resolved storage layout and temporary directory, or why they could not be resolved.
    storage: Result<(StorageLayout, PathBuf), String>,
    history: Vec<MetricPoint>,
    before: Option<Sample>,
    rates: Rates,
}

/// The counters of one host sample.
struct Sample {
    at_ms: i64,
    host: HostWork,
    memory: u64,
    ticks: HashMap<u32, u64>,
    mounts: HashMap<String, u64>,
}

impl Sample {
    fn of(h: &HostSnapshot) -> Self {
        Self {
            at_ms: h.timestamp_unix_ms,
            host: h.work,
            memory: h.memory.mem_available_bytes,
            ticks: h
                .processes
                .iter()
                .map(|p| (p.pid, p.cpu_time_ticks))
                .collect(),
            mounts: h
                .mounts
                .iter()
                .map(|m| (m.mount_point.clone(), m.used_bytes))
                .collect(),
        }
    }

    /// What happened between `self` and the later sample `now`.
    fn rates_until(&self, now: &Self) -> Rates {
        let seconds = (now.at_ms - self.at_ms) as f64 / 1_000.0;
        if seconds <= 0.0 {
            return Rates::default();
        }
        let total = now
            .host
            .cpu_total_ticks
            .saturating_sub(self.host.cpu_total_ticks) as f64;
        // A counter that went backwards belongs to another boot or a reused process id.
        let since = |after: u64, before: u64| after.checked_sub(before).map(|d| d as f64);
        let share = |ticks: f64| ticks / total;
        Rates {
            cpu_busy: since(now.host.cpu_busy_ticks, self.host.cpu_busy_ticks)
                .filter(|_| total > 0.0)
                .map(|d| share(d) * 100.0),
            disk: since(now.host.disk_read_bytes, self.host.disk_read_bytes)
                .zip(since(now.host.disk_write_bytes, self.host.disk_write_bytes))
                .filter(|_| now.host.cpus > 0)
                .map(|(r, w)| (r / seconds, w / seconds)),
            cores: now
                .ticks
                .iter()
                .filter(|_| total > 0.0)
                .filter_map(|(pid, after)| {
                    let ticks = since(*after, *self.ticks.get(pid)?)?;
                    Some((*pid, share(ticks) * f64::from(now.host.cpus)))
                })
                .collect(),
            memory: (now.memory as f64 - self.memory as f64) / seconds,
            growth: now
                .mounts
                .iter()
                .filter_map(|(mount, after)| {
                    let grown = *after as f64 - *self.mounts.get(mount)? as f64;
                    Some((mount.clone(), (grown / seconds).max(0.0)))
                })
                .collect(),
        }
    }
}

impl TuiSource {
    #[must_use]
    pub fn host(storage: Result<(StorageLayout, PathBuf), String>) -> Self {
        Self::Host(Box::new(HostSource {
            storage,
            history: Vec::new(),
            before: None,
            rates: Rates::default(),
        }))
    }

    /// Loads a fresh snapshot. Read failures become labelled `no_data` panels, never an error.
    pub fn load(&mut self) -> ObservabilitySnapshot {
        match self {
            Self::Demo => demo_observability_snapshot(),
            Self::Host(host) => {
                let mut inputs = host.read();
                if let Ok((layout, tmp_dir)) = &host.storage {
                    read_details(&mut inputs, layout, tmp_dir);
                }
                build_snapshot(&inputs)
            }
        }
    }

    /// Loads only what the home view shows, which skips every stored-data query.
    pub fn load_world(&mut self) -> World {
        match self {
            Self::Demo => demo_world(),
            Self::Host(host) => build_world(host.read()),
        }
        .with_models(self.models(), now_unix_ms())
    }

    /// Reads what running models say about themselves, which is a few small files.
    pub fn models(&self) -> Vec<FacetSet> {
        match self {
            Self::Demo => vec![demo_model(now_unix_ms())],
            Self::Host(host) => host.storage.as_ref().map_or_else(
                |_| Vec::new(),
                |(layout, _)| facets::read_all(&facets::dir(layout)),
            ),
        }
    }
}

impl TuiSource {
    /// Ranks who uses a resource, as `fabric blame` does.
    pub fn blame(&self, resource: &BlameResource) -> Result<BlameReport, String> {
        match self {
            Self::Demo => {
                let host = demo_host();
                Ok(CausalGraph::from_snapshot(&host, &[]).blame(resource, &host))
            }
            Self::Host(host) => {
                let (layout, tmp_dir) = host.storage.as_ref().map_err(Clone::clone)?;
                fetch_blame(layout, tmp_dir, resource)
            }
        }
    }
}

impl HostSource {
    /// Reads the host state and recent metrics.
    fn read(&mut self) -> Inputs {
        let now_ms = now_unix_ms();
        let (layout, tmp_dir) = match &self.storage {
            Ok(storage) => storage,
            Err(reason) => {
                return Inputs {
                    now_ms,
                    error: Some(reason.clone()),
                    ..Inputs::default()
                };
            }
        };
        let window_start = now_ms - WINDOW_MS;
        // The newest instant is read again, in case it was still being written last time.
        let since_ms = self
            .history
            .iter()
            .map(|p| p.timestamp_ms)
            .max()
            .map_or(window_start, |newest| newest.max(window_start));
        let news = match query_running_daemon(layout, &DaemonRequest::HotMetrics { since_ms }) {
            Some(DaemonResponse::HotMetrics { points }) => Some(points),
            _ => None,
        };
        let daemon = news.is_some();
        let news = match news {
            Some(points) => {
                self.history
                    .retain(|p| (window_start..since_ms).contains(&p.timestamp_ms));
                points
            }
            // Without a daemon nothing new is recorded, so what it stored is read once.
            None if self.history.is_empty() => stored_metrics(layout, window_start),
            None => Vec::new(),
        };
        self.history.extend(
            news.into_iter()
                .filter(|p| HISTORY_METRICS.contains(&p.name.as_str())),
        );
        let (host, error) = match fetch_snapshot(layout, tmp_dir) {
            Ok(host) => (Some(host), None),
            Err(err) => (None, Some(err)),
        };
        if let Some(h) = &host {
            let now = Sample::of(h);
            match &self.before {
                // The same sample again says nothing new about the pace.
                Some(before) if before.at_ms == now.at_ms => {}
                Some(before) => {
                    self.rates = before.rates_until(&now);
                    self.before = Some(now);
                }
                None => self.before = Some(now),
            }
        }
        Inputs {
            now_ms,
            daemon,
            host,
            error,
            metrics: self.history.clone(),
            rates: self.rates.clone(),
            ..Inputs::default()
        }
    }
}

fn stored_metrics(layout: &StorageLayout, since_ms: i64) -> Vec<MetricPoint> {
    HISTORY_METRICS
        .iter()
        .flat_map(|name| {
            let clause = format!("name={name}");
            query(
                layout,
                QueryDomain::Metrics,
                since_ms,
                &[clause],
                MAX_HISTORY_ROWS,
            )
        })
        .map(|row| MetricPoint {
            timestamp_ms: int(&row, "timestamp_ms"),
            name: text(&row, "name"),
            value: row["value"].as_f64().unwrap_or_default(),
            slice: text(&row, "slice"),
            unit: text(&row, "unit"),
            ..MetricPoint::default()
        })
        .collect()
}

#[derive(Default)]
struct Inputs {
    now_ms: i64,
    daemon: bool,
    host: Option<HostSnapshot>,
    drift: Option<DriftReport>,
    error: Option<String>,
    metrics: Vec<MetricPoint>,
    rates: Rates,
    spans: Vec<Span>,
    latest_log: Option<String>,
    annotations: Vec<ChangeAnnotation>,
}

struct Span {
    timestamp_ms: i64,
    trace_id: String,
    span_id: String,
    parent: Option<String>,
    service: String,
    name: String,
    duration_us: u64,
    status: String,
}

/// Adds what only the panel views show: traces, logs, change events, and drift.
fn read_details(inputs: &mut Inputs, layout: &StorageLayout, tmp_dir: &std::path::Path) {
    let since_ms = inputs.now_ms - WINDOW_MS;
    inputs.spans = query(layout, QueryDomain::Traces, since_ms, &[], MAX_TRACE_SPANS)
        .iter()
        .map(|row| Span {
            timestamp_ms: int(row, "timestamp_ms"),
            trace_id: text(row, "trace_id"),
            span_id: text(row, "span_id"),
            parent: Some(text(row, "parent_span_id")).filter(|p| !p.is_empty()),
            service: text(row, "service"),
            name: text(row, "name"),
            duration_us: (row["duration_ms"].as_f64().unwrap_or_default().max(0.0) * 1_000.0)
                as u64,
            status: text(row, "status"),
        })
        .collect();
    inputs.latest_log = query(layout, QueryDomain::Logs, since_ms, &[], 1)
        .first()
        .map(|row| text(row, "message"));
    inputs.annotations = ObservabilityBusStore::new(layout.data_dir())
        .load_bus()
        .map(|bus| bus.all().to_vec())
        .unwrap_or_default();
    if inputs.host.is_some() {
        inputs.drift = fetch_drift(layout, tmp_dir, None).ok();
    }
}

/// Runs one bounded stored query. An unreadable or absent store yields no rows, which the panels
/// report as missing data.
fn query(
    layout: &StorageLayout,
    domain: QueryDomain,
    since_ms: i64,
    where_clauses: &[String],
    limit: usize,
) -> Vec<Value> {
    if !layout.olap_dir().is_dir() {
        return Vec::new();
    }
    let spec = UnifiedQuerySpec {
        domain,
        since_ms: Some(since_ms),
        where_clauses: where_clauses.to_vec(),
        limit,
        ..UnifiedQuerySpec::default()
    };
    execute_unified_query_sync(layout.data_dir(), &spec, &[], None)
        .map(|result| result.rows)
        .unwrap_or_default()
}

fn text(row: &Value, key: &str) -> String {
    row[key].as_str().unwrap_or_default().to_owned()
}

fn int(row: &Value, key: &str) -> i64 {
    row[key].as_i64().unwrap_or_default()
}

/// Turns pairs of neighboring counter points into rates over time.
fn derived_rates(metrics: &[MetricPoint]) -> Vec<MetricPoint> {
    let mut samples: BTreeMap<i64, [Option<f64>; COUNTERS.len()]> = BTreeMap::new();
    for p in metrics {
        if let Some(i) = COUNTERS.iter().position(|name| *name == p.name) {
            samples.entry(p.timestamp_ms).or_default()[i] = Some(p.value);
        }
    }
    let samples: Vec<_> = samples.into_iter().collect();
    let mut out = Vec::new();
    for pair in samples.windows(2) {
        let [(from_ms, before), (at_ms, after)] = pair else {
            continue;
        };
        let since = |i: usize| Some(after[i]? - before[i]?).filter(|d: &f64| *d >= 0.0);
        let mut push = |name: &str, value: f64| {
            out.push(MetricPoint {
                timestamp_ms: *at_ms,
                name: name.into(),
                value,
                ..MetricPoint::default()
            });
        };
        if let (Some(busy), Some(total)) = (since(0), since(1))
            && total > 0.0
        {
            push(CPU_BUSY, busy / total * 100.0);
        }
        if let (Some(read), Some(written)) = (since(2), since(3)) {
            push(
                DISK_RATE,
                (read + written) * 1_000.0 / (at_ms - from_ms) as f64,
            );
        }
    }
    out
}

/// How fast each mount grew across the window, for mounts watched long enough.
fn mount_trends(metrics: &[MetricPoint]) -> BTreeMap<String, f64> {
    let mut ends: BTreeMap<&str, [(i64, f64); 2]> = BTreeMap::new();
    for p in metrics.iter().filter(|p| p.name == MOUNT_USED) {
        let at = (p.timestamp_ms, p.value);
        let [first, last] = ends.entry(&p.unit).or_insert([at, at]);
        if at.0 < first.0 {
            *first = at;
        }
        if at.0 > last.0 {
            *last = at;
        }
    }
    ends.into_iter()
        .filter(|(_, [first, last])| last.0 - first.0 >= MIN_TREND_MS)
        .map(|(mount, [first, last])| {
            let seconds = (last.0 - first.0) as f64 / 1_000.0;
            (mount.to_owned(), (last.1 - first.1) / seconds)
        })
        .collect()
}

fn build_world(mut inputs: Inputs) -> World {
    let rates = derived_rates(&inputs.metrics);
    let latest = |name: &str| rates.iter().rfind(|p| p.name == name).map(|p| p.value);
    // A single picture has no earlier sample of its own, but the daemon's history does.
    inputs.rates.cpu_busy = inputs.rates.cpu_busy.or_else(|| latest(CPU_BUSY));
    inputs.rates.disk = inputs
        .rates
        .disk
        .or_else(|| latest(DISK_RATE).map(|total| (total, 0.0)));
    inputs.metrics.extend(rates);
    let inputs = &inputs;
    let host = inputs.host.as_ref();
    let clock = format_rfc3339_ns(inputs.now_ms.saturating_mul(1_000_000))
        .and_then(|t| t.get(11..16).map(|hm| format!("{hm} UTC")))
        .unwrap_or_default();
    let cycle = inputs
        .metrics
        .iter()
        .filter(|p| p.name == COLLECT_DURATION)
        .max_by_key(|p| p.timestamp_ms);
    let footprint = match (host, inputs.daemon) {
        (Some(h), true) => format!(
            "Fabric uses {}{}",
            world::bytes(h.self_health.rss_bytes),
            cycle.map_or_else(String::new, |p| format!(
                " and {:.0} ms a look",
                p.value.max(1.0)
            )),
        ),
        _ => "collector off".into(),
    };
    World {
        source: source(inputs),
        beat: host.map_or(0, |h| (h.timestamp_unix_ms / 1_000) as u32),
        facts: host.map(|h| {
            Box::new(Facts {
                host: h.clone(),
                rates: inputs.rates.clone(),
                trends: mount_trends(&inputs.metrics),
            })
        }),
        hostname: host.map_or_else(String::new, |h| sanitize_terminal_text(&h.hostname)),
        clock,
        servers: host.map_or_else(Vec::new, |h| {
            world::servers(h, &inputs.rates, inputs.daemon, inputs.now_ms)
        }),
        meters: host.map_or_else(Vec::new, |h| meters(inputs, h)),
        footprint,
        error: inputs.error.as_deref().map(sanitize_terminal_text),
        models: Vec::new(),
    }
}

/// History for the home view. Each meter has a fixed full scale, so a small change looks small.
fn meters(inputs: &Inputs, h: &HostSnapshot) -> Vec<Meter> {
    let start = inputs.now_ms - WINDOW_MS;
    let meter = |label, metric: &str, now: String, scale: f64, full, unit| {
        let seen = || {
            inputs
                .metrics
                .iter()
                .filter(|p| p.name == metric)
                .filter(|p| (start..=inputs.now_ms).contains(&p.timestamp_ms))
                .map(|p| (p.value * scale).max(0.0) as u64)
        };
        Meter {
            label,
            now,
            // The highest value per bar, so a short burst still shows.
            series: bucketed(inputs, metric, scale, |_| true, |kept, new| new.1 > kept.1),
            full,
            unit,
            range: seen().min().zip(seen().max()),
        }
    };
    let mut out = Vec::new();
    // Several cards share one metric name, so only a single card has an unambiguous history.
    if let [g] = h.gpus.as_slice()
        && let Some(busy) = g.busy_pct
    {
        let now = format!("{busy:.0}%");
        out.push(meter("gpu", GPU_BUSY, now, 100.0, 10_000, Unit::Share));
    }
    if let Some(busy) = inputs.rates.cpu_busy {
        let now = format!("{busy:.0}%");
        out.push(meter("cpu", CPU_BUSY, now, 100.0, 10_000, Unit::Share));
    }
    let total = h.memory.mem_total_bytes;
    if total > 0 {
        let used = |available: u64| total.saturating_sub(available);
        let now = format!("{:.0}%", percent(used(h.memory.mem_available_bytes), total));
        let mut memory = meter("memory", MEM_AVAILABLE, now, 1.0, total, Unit::Bytes);
        // Read as memory in use, whose peak is the lowest amount available.
        memory.series = bucketed(
            inputs,
            MEM_AVAILABLE,
            1.0,
            |_| true,
            |kept, new| new.1 < kept.1,
        );
        for v in memory.series.iter_mut().filter(|v| **v != SERIES_GAP) {
            *v = used(*v);
        }
        memory.range = memory.range.map(|(low, high)| (used(high), used(low)));
        out.push(memory);
    }
    if let Some((read, written)) = inputs.rates.disk {
        let now = world::rate(read + written);
        let mut disk = meter("disk io", DISK_RATE, now, 1.0, 0, Unit::BytesPerSecond);
        disk.full = disk.range.map_or(0, |(_, high)| high).max(MIN_DISK_SCALE);
        out.push(disk);
    }
    let now = format!("{:.0}%", h.psi.memory_some.avg10);
    let full = 10_000;
    out.push(meter(
        "mem wait",
        MEM_PRESSURE,
        now,
        100.0,
        full,
        Unit::Share,
    ));
    out
}

const DEMO_NOW_MS: i64 = 1_797_528_000_000;

/// A made-up machine for `--demo`.
fn demo_host() -> HostSnapshot {
    const GIB: u64 = 1 << 30;
    let mount = |mount_point: &str, total: u64, used: u64| MountUsage {
        mount_point: mount_point.into(),
        total_bytes: total * GIB,
        used_bytes: used * GIB,
        available_bytes: (total - used) * GIB,
        used_pct: percent(used, total),
        ..MountUsage::default()
    };
    let process = |pid: u32, comm: &str, mib: u64| ProcessSample {
        pid,
        comm: comm.into(),
        cmdline: comm.into(),
        slice: "app.slice".into(),
        rss_bytes: mib << 20,
        ..ProcessSample::default()
    };
    let mut host = HostSnapshot {
        timestamp_unix_ms: DEMO_NOW_MS - 1_000,
        hostname: "demo-box".into(),
        gpus: vec![GpuDeviceStats {
            card: "card0".into(),
            vram_used_bytes: Some(21 * GIB),
            vram_total_bytes: Some(24 * GIB),
            busy_pct: Some(88.0),
            temperature_c: Some(71.0),
            ..GpuDeviceStats::default()
        }],
        processes: vec![
            process(4_101, "llama-server", 6_144),
            process(5_220, "firefox", 4_710),
            process(6_034, "rust-analyzer", 3_280),
            process(6_120, "codex", 1_024),
            process(1_702, "postgres", 890),
            process(2_044, "gnome-shell", 612),
        ],
        processes_total: 6,
        agents: vec![AgentSessionRecord {
            agent_name: "codex".into(),
            pids: vec![6_120],
            rss_bytes: GIB,
            ..AgentSessionRecord::default()
        }],
        mounts: vec![mount("/", 500, 210), mount("/models", 2_000, 1_960)],
        ..HostSnapshot::default()
    };
    host.memory.mem_total_bytes = 64 * GIB;
    host.memory.mem_available_bytes = 38 * GIB;
    host.work.cpus = 16;
    host.psi.cpu_some.avg10 = 2.0;
    host.self_health.rss_bytes = 11 << 20;
    host
}

/// The demo machine, going through the same code as a real one.
/// A made-up model whose queue backs up for ten seconds out of every thirty.
fn demo_model(now_ms: i64) -> FacetSet {
    let mut set = example_facets(now_ms);
    let t = now_ms.rem_euclid(3_600_000) as f64 / 1_000.0;
    let rush = (18.0..28.0).contains(&(t % 30.0));
    for f in &mut set.facets {
        let wave = 1.0 + 0.06 * (t / 3.0 + f.label.len() as f64).sin();
        f.value = match f.id.as_str() {
            "running" if rush => 16.0,
            "waiting" if rush => 11.0,
            "first" if rush => 2.9,
            "cache" if rush => 91.0,
            "running" => (f.value * wave).round(),
            "waiting" => f.value,
            _ => f.value * wave,
        };
    }
    set
}

fn demo_world() -> World {
    const GIB: f64 = 1_073_741_824.0;
    const MIB: f64 = 1_048_576.0;
    const STEP_MS: i64 = 15_000;
    let points = SERIES_BUCKETS as i64;
    let (mut busy, mut read) = (0.0, 0.0);
    let mut metrics = Vec::new();
    for i in 0..points {
        let wave = (i as f64 / 6.0).sin();
        busy += 0.31 + 0.12 * wave;
        read += (70.0 + 55.0 * (i as f64 / 3.0).cos()) * MIB * 15.0;
        metrics.extend(
            [
                (GPU_BUSY, 70.0 + wave * 25.0),
                (MEM_AVAILABLE, (38.0 - wave * 3.0) * GIB),
                (MEM_PRESSURE, 0.0),
                (COLLECT_DURATION, 6.0),
                (CPU_BUSY_TICKS, busy),
                (CPU_TOTAL_TICKS, (i + 1) as f64),
                (DISK_READ, read),
                (DISK_WRITTEN, 0.0),
            ]
            .map(|(name, value)| MetricPoint {
                timestamp_ms: DEMO_NOW_MS - (points - 1 - i) * STEP_MS,
                name: name.into(),
                value,
                ..MetricPoint::default()
            }),
        );
        // The download that is filling /models.
        metrics.push(MetricPoint {
            timestamp_ms: DEMO_NOW_MS - (points - 1 - i) * STEP_MS,
            name: MOUNT_USED.into(),
            unit: "/models".into(),
            value: 1_960.0 * GIB - (points - 1 - i) as f64 * 15.0 * 60.0 * MIB,
            ..MetricPoint::default()
        });
    }
    World {
        source: SnapshotSource::Demo,
        ..build_world(Inputs {
            now_ms: DEMO_NOW_MS,
            daemon: true,
            host: Some(demo_host()),
            metrics,
            rates: Rates {
                cores: HashMap::from([
                    (4_101, 1.0),
                    (5_220, 0.6),
                    (6_034, 2.4),
                    (6_120, 0.35),
                    (1_702, 0.1),
                ]),
                memory: 2e6,
                growth: HashMap::from([("/models".into(), 60.0 * MIB)]),
                ..Rates::default()
            },
            ..Inputs::default()
        })
    }
}

fn source(inputs: &Inputs) -> SnapshotSource {
    match (&inputs.host, inputs.daemon) {
        (None, _) => SnapshotSource::Unavailable,
        (Some(_), true) => SnapshotSource::Daemon,
        (Some(_), false) => SnapshotSource::Sampled,
    }
}

fn build_snapshot(inputs: &Inputs) -> ObservabilitySnapshot {
    let window_to_s = inputs.now_ms.div_euclid(1_000);
    let window_from_s = window_to_s - WINDOW_MS / 1_000;
    let mut annotations: Vec<ChangeAnnotation> = inputs
        .annotations
        .iter()
        .filter(|a| (window_from_s..=window_to_s).contains(&a.timestamp_unix_s))
        .cloned()
        .collect();
    annotations.sort_by_key(|a| std::cmp::Reverse(a.timestamp_unix_s));
    let traces = latest_trace(&inputs.spans);

    let mut panels = Vec::with_capacity(15);
    panels.extend(reliability_panels(inputs, &traces));
    panels.extend(agent_panels(inputs));
    panels.extend(platform_panels(inputs, annotations.len()));
    panels.extend(infra_panels(inputs));
    panels.extend(collector_panels(inputs));

    ObservabilitySnapshot {
        source: source(inputs),
        window_from_s,
        window_to_s,
        now_utc: format_rfc3339_ns(window_to_s.saturating_mul(1_000_000_000))
            .and_then(|t| t.split_once('.').map(|(whole, _)| format!("{whole}Z")))
            .unwrap_or_default(),
        env: "local".into(),
        region: inputs
            .host
            .as_ref()
            .map_or_else(|| "unknown".into(), |h| h.hostname.clone()),
        service: "all".into(),
        panels,
        annotations,
        traces,
        ai_trajectories: Vec::new(),
        hosts: inputs
            .host
            .iter()
            .map(|h| host_row(h, inputs.latest_log.as_deref()))
            .collect(),
        release_diffs: Vec::new(),
    }
}

/// Assigns `t0-r<row>-c<column>` identifiers matching the canonical Tier 0 dashboard.
fn panel(row: u8, column: u8, title: &str) -> PanelTelemetry {
    PanelTelemetry {
        panel_id: format!("t0-r{row}-c{column}"),
        title: title.into(),
        perspective: match row {
            1 => Perspective::Reliability,
            2 => Perspective::AiMl,
            3 => Perspective::Platform,
            4 => Perspective::Infra,
            _ => Perspective::Observability,
        },
        headline: "no data".into(),
        subtitle: String::new(),
        severity: AlertSeverity::Ok,
        series: Vec::new(),
        scale_max: None,
        heatmap_rows: Vec::new(),
        heatmap_labels: Vec::new(),
        histogram: None,
        kpi_label: None,
        no_data: true,
    }
}

trait PanelExt {
    fn missing(self, reason: &str) -> Self;
    fn value(self, headline: String, subtitle: String, severity: AlertSeverity) -> Self;
    fn series(self, series: Vec<u64>) -> Self;
    fn full_at(self, value: u64) -> Self;
    fn kpi(self, label: &str) -> Self;
}

impl PanelExt for PanelTelemetry {
    fn missing(mut self, reason: &str) -> Self {
        self.subtitle = sanitize_terminal_text(reason);
        self
    }

    fn value(mut self, headline: String, subtitle: String, severity: AlertSeverity) -> Self {
        // Paths, unit names, and summaries come from the host and may hold control characters.
        self.headline = sanitize_terminal_text(&headline);
        self.subtitle = sanitize_terminal_text(&subtitle);
        self.severity = severity;
        self.no_data = false;
        self
    }

    fn series(mut self, series: Vec<u64>) -> Self {
        self.series = series;
        self
    }

    fn full_at(mut self, value: u64) -> Self {
        self.scale_max = Some(value);
        self
    }

    fn kpi(mut self, label: &str) -> Self {
        self.kpi_label = Some(label.into());
        self
    }
}

/// Classifies `value` where larger is worse.
fn above(value: f64, ticket: f64, page: f64) -> AlertSeverity {
    if value >= page {
        AlertSeverity::Page
    } else if value >= ticket {
        AlertSeverity::Ticket
    } else {
        AlertSeverity::Ok
    }
}

fn bytes(value: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = value as f64;
    if value >= GIB {
        format!("{:.1} GiB", value / GIB)
    } else {
        format!("{:.0} MiB", value / (GIB / 1024.0))
    }
}

fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

/// Last value per bucket across the window; buckets without a sample stay gaps.
fn series(
    inputs: &Inputs,
    name: &str,
    scale: f64,
    keep: impl Fn(&MetricPoint) -> bool,
) -> Vec<u64> {
    bucketed(inputs, name, scale, keep, |kept, new| new.0 >= kept.0)
}

/// Splits the window into equal buckets and keeps one `(time, value)` in each: the first, unless
/// `prefer` picks the newer one over the one kept so far.
fn bucketed(
    inputs: &Inputs,
    name: &str,
    scale: f64,
    keep: impl Fn(&MetricPoint) -> bool,
    prefer: impl Fn((i64, u64), (i64, u64)) -> bool,
) -> Vec<u64> {
    let start = inputs.now_ms - WINDOW_MS;
    let mut buckets: Vec<Option<(i64, u64)>> = vec![None; SERIES_BUCKETS];
    for p in &inputs.metrics {
        if p.name != name || !keep(p) || !(start..=inputs.now_ms).contains(&p.timestamp_ms) {
            continue;
        }
        let idx = ((p.timestamp_ms - start) as usize * SERIES_BUCKETS / WINDOW_MS as usize)
            .min(SERIES_BUCKETS - 1);
        let new = (p.timestamp_ms, (p.value * scale).max(0.0) as u64);
        if buckets[idx].is_none_or(|kept| prefer(kept, new)) {
            buckets[idx] = Some(new);
        }
    }
    if buckets.iter().all(Option::is_none) {
        return Vec::new();
    }
    buckets
        .into_iter()
        .map(|b| b.map_or(SERIES_GAP, |(_, v)| v))
        .collect()
}

fn missing_host(inputs: &Inputs) -> &str {
    inputs
        .error
        .as_deref()
        .unwrap_or("host telemetry could not be read")
}

fn reliability_panels(inputs: &Inputs, traces: &[TraceSpanRow]) -> [PanelTelemetry; 3] {
    let pressure = panel(1, 1, "Pressure Stall (10s)");
    let units = panel(1, 2, "Systemd Units");
    let (pressure, units) = match &inputs.host {
        None => (
            pressure.missing(missing_host(inputs)),
            units.missing(missing_host(inputs)),
        ),
        Some(h) => {
            let psi = &h.psi;
            let worst = psi.memory_some.avg10.max(psi.io_some.avg10);
            let pressure = pressure
                .value(
                    format!(
                        "mem {:.1}% io {:.1}%",
                        psi.memory_some.avg10, psi.io_some.avg10
                    ),
                    format!("cpu {:.1}% | share of time stalled", psi.cpu_some.avg10),
                    above(worst, 10.0, 40.0),
                )
                .series(series(inputs, MEM_PRESSURE, 100.0, |_| true))
                .full_at(10_000)
                .kpi("PSI");
            let failed = h
                .units
                .iter()
                .filter(|u| u.active_state == "failed")
                .count();
            let flagged = h
                .units
                .iter()
                .filter(|u| u.orphaned_reason.is_some())
                .count();
            let units = if h.units.is_empty() {
                units.missing("no systemd units visible on this host")
            } else {
                let first = h.units.iter().find(|u| u.orphaned_reason.is_some());
                units
                    .value(
                        format!("{failed} failed {flagged} flagged"),
                        first.map_or_else(
                            || format!("{} units tracked", h.units.len()),
                            |u| u.name.clone(),
                        ),
                        if failed > 0 {
                            AlertSeverity::Ticket
                        } else {
                            AlertSeverity::Ok
                        },
                    )
                    .kpi("FAILED")
            };
            (pressure, units)
        }
    };

    let latency = panel(1, 3, "Span Latency p50/p95/p99");
    let mut durations: Vec<u64> = inputs.spans.iter().map(|s| s.duration_us).collect();
    durations.sort_unstable();
    let latency = if durations.is_empty() {
        latency.missing("no spans ingested in this window")
    } else {
        let rank = |pct: usize| durations[(durations.len() * pct).div_ceil(100).max(1) - 1];
        let hist = LatencyHistogramQuantiles {
            p50_us: rank(50),
            p95_us: rank(95),
            p99_us: rank(99),
            exemplar_trace_id: traces
                .first()
                .map(|t| t.trace_id.clone())
                .unwrap_or_default(),
        };
        let errors = inputs.spans.iter().filter(|s| is_error(&s.status)).count();
        let mut latency = latency
            .value(
                format!(
                    "p99 {}ms p50 {}ms",
                    hist.p99_us / 1_000,
                    hist.p50_us / 1_000
                ),
                format!("{errors} errors in latest {} spans", durations.len()),
                if errors > 0 {
                    AlertSeverity::Ticket
                } else {
                    AlertSeverity::Ok
                },
            )
            .kpi("P99");
        latency.histogram = Some(hist);
        latency
    };
    [pressure, units, latency]
}

fn agent_panels(inputs: &Inputs) -> [PanelTelemetry; 3] {
    let sessions = panel(2, 1, "Agent Sessions");
    let memory = panel(2, 2, "Agent Memory");
    let evals = panel(2, 3, "Model Quality").missing("no collector reports model evals");
    let Some(h) = &inputs.host else {
        let reason = missing_host(inputs);
        return [sessions.missing(reason), memory.missing(reason), evals];
    };
    // Fabric's own processes are collector overhead, not agent work.
    let agents: Vec<_> = h
        .agents
        .iter()
        .filter(|a| a.agent_name != "fabric")
        .collect();
    let pids: usize = agents.iter().map(|a| a.pids.len()).sum();
    let mut names: Vec<&str> = agents.iter().map(|a| a.agent_name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let rss: u64 = agents.iter().map(|a| a.rss_bytes).sum();
    let largest = agents.iter().max_by_key(|a| a.rss_bytes);
    [
        sessions
            .value(
                format!("{} active", agents.len()),
                if names.is_empty() {
                    "no agent process found".into()
                } else {
                    format!("pids {pids} | {}", names.join(", "))
                },
                AlertSeverity::Ok,
            )
            .kpi("AGENTS"),
        memory
            .value(
                format!("{} resident", bytes(rss)),
                largest.map_or_else(
                    || "no agent process found".into(),
                    |a| format!("largest {} {}", a.agent_name, bytes(a.rss_bytes)),
                ),
                AlertSeverity::Ok,
            )
            .series(series(inputs, SLICE_MEMORY, 1.0, |p| {
                p.slice == "agent.slice"
            })),
        evals,
    ]
}

fn platform_panels(inputs: &Inputs, changes: usize) -> [PanelTelemetry; 3] {
    let drift = panel(3, 1, "Drift Findings");
    let drift = match &inputs.drift {
        None => drift.missing(missing_host(inputs)),
        Some(report) => {
            let rank = |f: &&fabric_core::PillarFinding| match f.severity.as_str() {
                "critical" => 0,
                "warn" => 1,
                _ => 2,
            };
            drift
                .value(
                    format!(
                        "{} findings ({} critical)",
                        report.critical_count + report.warn_count,
                        report.critical_count
                    ),
                    report
                        .findings
                        .iter()
                        .min_by_key(rank)
                        .map_or_else(|| "no findings".into(), |f| f.summary.clone()),
                    if report.critical_count > 0 {
                        AlertSeverity::Page
                    } else if report.warn_count > 0 {
                        AlertSeverity::Ticket
                    } else {
                        AlertSeverity::Ok
                    },
                )
                .kpi("DRIFT")
        }
    };
    let files = panel(3, 2, "Tracked Files");
    let files = match &inputs.host {
        None => files.missing(missing_host(inputs)),
        Some(h) => match h.fs_churn.iter().max_by_key(|f| f.size_bytes) {
            None => files.missing("no files tracked under the watched mounts"),
            Some(top) => files.value(
                format!(
                    "{} in {} paths",
                    bytes(h.fs_churn.iter().map(|f| f.size_bytes).sum()),
                    h.fs_churn.len()
                ),
                format!("{} {}", bytes(top.size_bytes), top.path),
                AlertSeverity::Ok,
            ),
        },
    };
    let changes = panel(3, 3, "Change Events").value(
        format!("{changes} in window"),
        "from the change annotation bus".into(),
        AlertSeverity::Ok,
    );
    [drift, files, changes]
}

fn infra_panels(inputs: &Inputs) -> [PanelTelemetry; 3] {
    let memory = panel(4, 1, "Memory Available");
    let disk = panel(4, 2, "Fullest Mount");
    let gpu = panel(4, 3, "GPU");
    let Some(h) = &inputs.host else {
        let reason = missing_host(inputs);
        return [memory, disk, gpu].map(|p| p.missing(reason));
    };
    let available = percent(h.memory.mem_available_bytes, h.memory.mem_total_bytes);
    let memory = if h.memory.mem_total_bytes == 0 {
        memory.missing("memory totals could not be read")
    } else {
        memory
            .value(
                format!(
                    "{} ({available:.0}% free)",
                    bytes(h.memory.mem_available_bytes)
                ),
                format!(
                    "of {} | swap used {}",
                    bytes(h.memory.mem_total_bytes),
                    bytes(h.memory.swap_used_bytes)
                ),
                above(100.0 - available, 90.0, 95.0),
            )
            .series(series(inputs, MEM_AVAILABLE, 1.0, |_| true))
            .full_at(h.memory.mem_total_bytes)
            .kpi("MEM")
    };
    let disk = match h
        .mounts
        .iter()
        .max_by(|a, b| a.used_pct.total_cmp(&b.used_pct))
    {
        None => disk.missing("no mounts could be read"),
        Some(m) => disk
            .value(
                format!("{:.0}% used", m.used_pct),
                format!("{} | {} free", m.mount_point, bytes(m.available_bytes)),
                above(m.used_pct, 90.0, 97.0),
            )
            .series(series(inputs, MOUNT_USED, 1.0, |p| p.unit == m.mount_point))
            .full_at(m.total_bytes)
            .kpi("DISK"),
    };
    let gpu = match h
        .gpus
        .iter()
        .find(|g| g.busy_pct.is_some())
        .or(h.gpus.first())
    {
        None => gpu.missing("no GPU found on this host"),
        Some(g) => {
            let vram = match (g.vram_used_bytes, g.vram_total_bytes) {
                (Some(used), Some(total)) => format!("VRAM {} of {}", bytes(used), bytes(total)),
                _ => "VRAM not reported".into(),
            };
            let panel = match g.busy_pct {
                None => gpu.missing(&format!("{} does not report utilization | {vram}", g.card)),
                Some(busy) => gpu
                    .value(
                        format!("{busy:.0}% busy"),
                        format!("{} {} | {vram}", g.vendor, g.card),
                        AlertSeverity::Ok,
                    )
                    .kpi("GPU"),
            };
            // Cards are told apart by label; one line cannot show several of them.
            if h.gpus.len() == 1 {
                panel
                    .series(series(inputs, GPU_BUSY, 1.0, |_| true))
                    .full_at(100)
            } else {
                panel
            }
        }
    };
    [memory, disk, gpu]
}

fn collector_panels(inputs: &Inputs) -> [PanelTelemetry; 3] {
    let overhead = panel(5, 1, "Collector Overhead");
    let duration = panel(5, 2, "Collection Time");
    let freshness = panel(5, 3, "Data Freshness");
    let (true, Some(h)) = (inputs.daemon, &inputs.host) else {
        return [overhead, duration, freshness]
            .map(|p| p.missing("collector is off; run `fabric daemon`"));
    };
    let health = &h.self_health;
    let rss_mib = health.rss_bytes as f64 / (1024.0 * 1024.0);
    let latest = inputs
        .metrics
        .iter()
        .filter(|p| p.name == COLLECT_DURATION)
        .max_by_key(|p| p.timestamp_ms);
    let age_s = (inputs.now_ms - h.timestamp_unix_ms).max(0) / 1_000;
    [
        overhead.value(
            format!("{} RSS", bytes(health.rss_bytes)),
            format!(
                "{} open files | shedding {}",
                health.open_fds,
                if health.self_shedding_active {
                    "on"
                } else {
                    "off"
                }
            ),
            above(rss_mib, 100.0, 200.0),
        ),
        match latest {
            None => duration.missing("no collection timing recorded yet"),
            Some(p) => duration
                .value(
                    format!("{:.0}ms last cycle", p.value),
                    "time to read the host once".into(),
                    AlertSeverity::Ok,
                )
                .series(series(inputs, COLLECT_DURATION, 1_000.0, |_| true)),
        },
        freshness
            .value(
                format!("{age_s}s old"),
                format!("{} events dropped since start", health.dropped_events_total),
                above(age_s as f64, 15.0, 60.0),
            )
            .kpi("AGE"),
    ]
}

fn host_row(h: &HostSnapshot, latest_log: Option<&str>) -> HostGpuRow {
    let gpu = h.gpus.first();
    let bps = |pct: f64| (pct.clamp(0.0, 100.0) * 100.0) as u32;
    HostGpuRow {
        node_id: sanitize_terminal_text(&h.hostname),
        cpu_psi_bps: bps(h.psi.cpu_some.avg10),
        mem_psi_bps: bps(h.psi.memory_some.avg10),
        gpu_util_pct: gpu
            .and_then(|g| g.busy_pct)
            .map(|v| v.clamp(0.0, 100.0) as u8),
        vram_free_mib: gpu
            .and_then(|g| Some(g.vram_total_bytes?.saturating_sub(g.vram_used_bytes?)))
            .map(|v| (v / (1024 * 1024)) as u32),
        temp_c: gpu
            .and_then(|g| g.temperature_c)
            .map(|v| v.clamp(0.0, 255.0) as u8),
        journal_line: latest_log.map_or_else(
            || "no log lines stored in this window".into(),
            sanitize_terminal_text,
        ),
    }
}

fn is_error(status: &str) -> bool {
    status.parse::<u16>().map_or_else(
        |_| status.to_ascii_lowercase().starts_with("err"),
        |code| code >= 500,
    )
}

/// Lays out the most recent trace as waterfall rows, parents before children.
fn latest_trace(spans: &[Span]) -> Vec<TraceSpanRow> {
    let Some(latest) = spans.iter().max_by_key(|s| s.timestamp_ms) else {
        return Vec::new();
    };
    let mut trace: Vec<&Span> = spans
        .iter()
        .filter(|s| s.trace_id == latest.trace_id)
        .collect();
    trace.sort_by_key(|s| (s.timestamp_ms, std::cmp::Reverse(s.duration_us)));
    let start_ms = trace[0].timestamp_ms;
    let parents: BTreeMap<&str, Option<&str>> = trace
        .iter()
        .map(|s| (s.span_id.as_str(), s.parent.as_deref()))
        .collect();
    let mut children: BTreeMap<&str, Vec<&Span>> = BTreeMap::new();
    let mut stack: Vec<(&Span, u8)> = Vec::new();
    for span in &trace {
        match span.parent.as_deref() {
            Some(p) if p != span.span_id && parents.contains_key(p) => {
                children.entry(p).or_default().push(span);
            }
            _ => stack.push((span, 0)),
        }
    }
    stack.reverse();
    let mut rows = Vec::new();
    while let Some((span, depth)) = stack.pop() {
        if rows.len() == MAX_WATERFALL_SPANS {
            break;
        }
        rows.push(TraceSpanRow {
            trace_id: sanitize_terminal_text(&span.trace_id),
            span_id: sanitize_terminal_text(&span.span_id),
            depth,
            service: sanitize_terminal_text(&span.service),
            operation: sanitize_terminal_text(&span.name),
            start_us: (span.timestamp_ms - start_ms).max(0) as u64 * 1_000,
            duration_us: span.duration_us,
            status: sanitize_terminal_text(&span.status),
            is_error: is_error(&span.status),
        });
        // Removing the entry visits each parent once even if span ids repeat.
        for child in children
            .remove(span.span_id.as_str())
            .unwrap_or_default()
            .into_iter()
            .rev()
        {
            stack.push((child, depth.saturating_add(1)));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: i64 = 1_800_000_000_000;

    fn host() -> HostSnapshot {
        let mut host = HostSnapshot {
            timestamp_unix_ms: NOW_MS - 2_000,
            hostname: "box".into(),
            mounts: vec![
                MountUsage {
                    mount_point: "/".into(),
                    used_pct: 40.0,
                    ..Default::default()
                },
                MountUsage {
                    mount_point: "/data".into(),
                    used_pct: 98.0,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        host.memory.mem_total_bytes = 16 << 30;
        host.memory.mem_available_bytes = 8 << 30;
        host
    }

    fn by_id<'a>(snap: &'a ObservabilitySnapshot, id: &str) -> &'a PanelTelemetry {
        snap.panels.iter().find(|p| p.panel_id == id).unwrap()
    }

    fn span(id: &str, parent: Option<&str>, offset_ms: i64, ms: u64, status: &str) -> Span {
        Span {
            timestamp_ms: NOW_MS - 10_000 + offset_ms,
            trace_id: "t1".into(),
            span_id: id.into(),
            parent: parent.map(Into::into),
            service: "svc".into(),
            name: id.into(),
            duration_us: ms * 1_000,
            status: status.into(),
        }
    }

    #[test]
    fn unreadable_host_reports_no_data_with_the_reason() {
        let snap = build_snapshot(&Inputs {
            now_ms: NOW_MS,
            error: Some("permission denied".into()),
            ..Inputs::default()
        });
        assert_eq!(snap.source, SnapshotSource::Unavailable);
        assert_eq!(snap.panels.len(), 15);
        // The change bus is a local count, so zero is a measurement; nothing else is known.
        for p in snap.panels.iter().filter(|p| p.panel_id != "t0-r3-c3") {
            assert!(p.no_data, "{} must not claim a value", p.panel_id);
            assert!(!p.subtitle.is_empty(), "{} must say why", p.panel_id);
        }
        assert_eq!(by_id(&snap, "t0-r4-c1").subtitle, "permission denied");
        assert!(snap.hosts.is_empty() && snap.traces.is_empty());
        assert!(snap.ai_trajectories.is_empty() && snap.release_diffs.is_empty());
    }

    #[test]
    fn panels_show_measured_values_and_leave_unmeasured_ones_blank() {
        let snap = build_snapshot(&Inputs {
            now_ms: NOW_MS,
            host: Some(host()),
            drift: Some(DriftReport::default()),
            ..Inputs::default()
        });
        assert_eq!(snap.source, SnapshotSource::Sampled);
        assert_eq!(snap.region, "box");
        let memory = by_id(&snap, "t0-r4-c1");
        assert_eq!(memory.headline, "8.0 GiB (50% free)");
        assert_eq!(memory.severity, AlertSeverity::Ok);
        let disk = by_id(&snap, "t0-r4-c2");
        assert_eq!(
            (disk.headline.as_str(), disk.severity),
            ("98% used", AlertSeverity::Page)
        );
        assert!(by_id(&snap, "t0-r4-c3").no_data, "no GPU on this host");
        // On-demand self health describes the CLI process, not a collector.
        assert!((1..=3).all(|c| by_id(&snap, &format!("t0-r5-c{c}")).no_data));
        assert_eq!(snap.hosts[0].gpu_util_pct, None);
    }

    #[test]
    fn a_gpu_without_utilization_is_not_reported_as_idle() {
        let mut h = host();
        h.gpus = vec![GpuDeviceStats {
            card: "card0".into(),
            ..Default::default()
        }];
        let snap = build_snapshot(&Inputs {
            now_ms: NOW_MS,
            host: Some(h),
            ..Inputs::default()
        });
        assert!(by_id(&snap, "t0-r4-c3").no_data);
    }

    #[test]
    fn series_keeps_the_last_value_per_bucket_and_marks_gaps() {
        let point = |age_ms, value| MetricPoint {
            timestamp_ms: NOW_MS - age_ms,
            name: MEM_AVAILABLE.into(),
            value,
            ..MetricPoint::default()
        };
        let inputs = Inputs {
            now_ms: NOW_MS,
            metrics: vec![
                point(0, 9.0),
                point(1_000, 8.0),
                point(WINDOW_MS, 5.0),
                point(WINDOW_MS + 1, 1.0),
            ],
            ..Inputs::default()
        };
        let out = series(&inputs, MEM_AVAILABLE, 1.0, |_| true);
        assert_eq!(out.len(), SERIES_BUCKETS);
        assert_eq!((out[0], out[SERIES_BUCKETS - 1]), (5, 9));
        assert!(out[1..SERIES_BUCKETS - 1].iter().all(|v| *v == SERIES_GAP));
        assert!(series(&inputs, GPU_BUSY, 1.0, |_| true).is_empty());
    }

    #[test]
    fn rates_come_from_two_samples_and_survive_a_counter_reset() {
        let sample = |at_ms, busy, total, read, ticks| Sample {
            at_ms,
            host: HostWork {
                cpus: 4,
                cpu_busy_ticks: busy,
                cpu_total_ticks: total,
                disk_read_bytes: read,
                disk_write_bytes: 0,
            },
            memory: 0,
            ticks: HashMap::from([(1, ticks), (2, 5)]),
            mounts: HashMap::from([("/".into(), read)]),
        };
        let first = sample(0, 100, 1_000, 0, 10);
        let rates = first.rates_until(&sample(2_000, 300, 1_800, 4_000, 210));
        assert_eq!(rates.cpu_busy, Some(25.0));
        assert_eq!(rates.disk, Some((2_000.0, 0.0)));
        assert_eq!((rates.cores[&1], rates.cores[&2]), (1.0, 0.0));
        assert_eq!(rates.growth["/"], 2_000.0);
        // Another boot, or the same sample twice, claims nothing.
        let reset = sample(1, 100, 1_000, 9, 10).rates_until(&sample(2_000, 1, 10, 1, 0));
        assert_eq!((reset.cpu_busy, reset.disk), (None, None));
        assert!(reset.cores.is_empty());
        assert_eq!(first.rates_until(&first), Rates::default());
    }

    #[test]
    fn counter_history_becomes_rates_and_disks_need_time_for_a_trend() {
        let point = |at_ms, name: &str, value| MetricPoint {
            timestamp_ms: at_ms,
            name: name.into(),
            unit: "/data".into(),
            value,
            ..MetricPoint::default()
        };
        let metrics = [
            point(0, CPU_BUSY_TICKS, 0.0),
            point(0, CPU_TOTAL_TICKS, 0.0),
            point(2_000, CPU_BUSY_TICKS, 50.0),
            point(2_000, CPU_TOTAL_TICKS, 200.0),
        ];
        let rates = derived_rates(&metrics);
        assert_eq!(rates.len(), 1);
        assert_eq!((rates[0].name.as_str(), rates[0].value), (CPU_BUSY, 25.0));
        let used = [
            point(MIN_TREND_MS, MOUNT_USED, 600.0),
            point(0, MOUNT_USED, 0.0),
        ];
        assert_eq!(mount_trends(&used)["/data"], 2.0);
        assert!(mount_trends(&used[..1]).is_empty());
    }

    #[test]
    fn a_burst_between_two_bars_still_shows() {
        // Eight seconds of samples, all in one bar: quiet, a burst, and quiet again.
        let metrics = [(8_000, 0.0), (6_000, 0.0), (4_000, 2e9), (2_000, 2e9)]
            .iter()
            .flat_map(|&(age_ms, value)| {
                [(DISK_READ, value), (DISK_WRITTEN, 0.0)].map(|(name, value)| MetricPoint {
                    timestamp_ms: NOW_MS - age_ms,
                    name: name.into(),
                    value,
                    ..MetricPoint::default()
                })
            })
            .collect();
        let world = build_world(Inputs {
            now_ms: NOW_MS,
            host: Some(host()),
            metrics,
            ..Inputs::default()
        });
        let disk = world.meters.iter().find(|m| m.label == "disk io").unwrap();
        assert_eq!(disk.now, "idle");
        assert_eq!(disk.range, Some((0, 1_000_000_000)));
        assert_eq!(disk.series.last(), Some(&1_000_000_000));
    }

    #[test]
    fn latest_trace_nests_children_and_survives_cycles() {
        let mut spans = vec![
            span("late", Some("root"), 30, 5, "error"),
            span("early", Some("root"), 10, 15, "ok"),
            span("leaf", Some("early"), 12, 3, "200"),
            span("root", None, 0, 50, "ok"),
            span("orphan", Some("missing"), 40, 1, "503"),
        ];
        let rows = latest_trace(&spans);
        let shape: Vec<(&str, u8, bool)> = rows
            .iter()
            .map(|r| (r.span_id.as_str(), r.depth, r.is_error))
            .collect();
        assert_eq!(
            shape,
            [
                ("root", 0, false),
                ("early", 1, false),
                ("leaf", 2, false),
                ("late", 1, true),
                ("orphan", 0, true),
            ]
        );
        assert_eq!(rows[1].start_us, 10_000);
        spans = vec![
            span("a", Some("b"), 0, 1, "ok"),
            span("b", Some("a"), 0, 1, "ok"),
        ];
        assert!(latest_trace(&spans).is_empty());
    }
}
