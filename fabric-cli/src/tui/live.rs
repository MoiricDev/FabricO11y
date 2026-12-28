#![forbid(unsafe_code)]
//! Builds the TUI snapshot from this host's own telemetry.
//!
//! Every value comes from the collector daemon, an on-demand host sample, or stored Parquet. A
//! signal nothing collects is marked `no_data` with the reason; it never gets a placeholder value.

use super::world::{self, Meter, World};
use crate::{fetch_drift, fetch_snapshot};
use fabric_app::demo_observability_snapshot;
use fabric_collect::{DaemonRequest, DaemonResponse, query_running_daemon};
use fabric_core::{
    AgentSessionRecord, AlertSeverity, ChangeAnnotation, DriftReport, GpuDeviceStats, HostGpuRow,
    HostSnapshot, LatencyHistogramQuantiles, MetricPoint, MountUsage, ObservabilitySnapshot,
    PanelTelemetry, Perspective, ProcessSample, SERIES_GAP, SnapshotSource, StorageLayout,
    TraceSpanRow, format_rfc3339_ns, sanitize_terminal_text,
};
use fabric_query::unified::{QueryDomain, UnifiedQuerySpec, execute_unified_query_sync};
use fabric_store::{ObservabilityBusStore, now_unix_ms};
use serde_json::Value;
use std::collections::BTreeMap;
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
const HISTORY_METRICS: [&str; 6] = [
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
}

impl TuiSource {
    #[must_use]
    pub fn host(storage: Result<(StorageLayout, PathBuf), String>) -> Self {
        Self::Host(Box::new(HostSource {
            storage,
            history: Vec::new(),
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
            Self::Host(host) => build_world(&host.read()),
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
        Inputs {
            now_ms,
            daemon,
            host,
            error,
            metrics: self.history.clone(),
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

fn build_world(inputs: &Inputs) -> World {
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
        hostname: host.map_or_else(String::new, |h| sanitize_terminal_text(&h.hostname)),
        clock,
        servers: host.map_or_else(Vec::new, |h| {
            world::servers(h, inputs.daemon, inputs.now_ms)
        }),
        meters: host.map_or_else(Vec::new, |h| meters(inputs, h)),
        footprint,
        error: inputs.error.as_deref().map(sanitize_terminal_text),
    }
}

/// History for the home view. Each meter has a fixed full scale, so a small change looks small.
fn meters(inputs: &Inputs, h: &HostSnapshot) -> Vec<Meter> {
    let mut out = Vec::new();
    // Several cards share one metric name, so only a single card has an unambiguous history.
    if let [g] = h.gpus.as_slice()
        && let Some(busy) = g.busy_pct
    {
        out.push(Meter {
            label: "gpu",
            now: format!("{busy:.0}%"),
            series: series(inputs, GPU_BUSY, 1.0, |_| true),
            full: 100,
        });
    }
    let total = h.memory.mem_total_bytes;
    if total > 0 {
        let used = |available: u64| total.saturating_sub(available);
        out.push(Meter {
            label: "memory",
            now: format!("{:.0}%", percent(used(h.memory.mem_available_bytes), total)),
            series: series(inputs, MEM_AVAILABLE, 1.0, |_| true)
                .into_iter()
                .map(|v| if v == SERIES_GAP { v } else { used(v) })
                .collect(),
            full: total,
        });
    }
    out.push(Meter {
        label: "mem wait",
        now: format!("{:.0}%", h.psi.memory_some.avg10),
        series: series(inputs, MEM_PRESSURE, 100.0, |_| true),
        full: 10_000,
    });
    out
}

/// A made-up machine for `--demo`, going through the same code as a real one.
fn demo_world() -> World {
    const GIB: u64 = 1 << 30;
    let now_ms = 1_797_528_000_000;
    let mount = |mount_point: &str, total: u64, used: u64| MountUsage {
        mount_point: mount_point.into(),
        total_bytes: total * GIB,
        used_bytes: used * GIB,
        available_bytes: (total - used) * GIB,
        used_pct: percent(used, total),
        ..MountUsage::default()
    };
    let mut host = HostSnapshot {
        timestamp_unix_ms: now_ms - 1_000,
        hostname: "demo-box".into(),
        gpus: vec![GpuDeviceStats {
            card: "card0".into(),
            vram_used_bytes: Some(21 * GIB),
            vram_total_bytes: Some(24 * GIB),
            busy_pct: Some(88.0),
            temperature_c: Some(71.0),
            ..GpuDeviceStats::default()
        }],
        processes: vec![ProcessSample {
            comm: "llama-server".into(),
            cmdline: "llama-server".into(),
            rss_bytes: 6 * GIB,
            ..ProcessSample::default()
        }],
        agents: vec![AgentSessionRecord {
            agent_name: "codex".into(),
            rss_bytes: GIB,
            ..AgentSessionRecord::default()
        }],
        mounts: vec![mount("/", 500, 210), mount("/models", 2_000, 1_960)],
        ..HostSnapshot::default()
    };
    host.memory.mem_total_bytes = 64 * GIB;
    host.memory.mem_available_bytes = 38 * GIB;
    host.psi.cpu_some.avg10 = 12.0;
    host.self_health.rss_bytes = 11 << 20;
    let metrics = (0..SERIES_BUCKETS as i64)
        .flat_map(|i| {
            let wave = ((i as f64) / 6.0).sin();
            [
                (GPU_BUSY, 70.0 + wave * 25.0),
                (MEM_AVAILABLE, (38.0 - wave * 3.0) * GIB as f64),
                (MEM_PRESSURE, 0.0),
                (COLLECT_DURATION, 6.0),
            ]
            .map(|(name, value)| MetricPoint {
                timestamp_ms: now_ms - i * 15_000,
                name: name.into(),
                value,
                ..MetricPoint::default()
            })
        })
        .collect();
    World {
        source: SnapshotSource::Demo,
        ..build_world(&Inputs {
            now_ms,
            daemon: true,
            host: Some(host),
            metrics,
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
    let start = inputs.now_ms - WINDOW_MS;
    let mut buckets: Vec<Option<(i64, u64)>> = vec![None; SERIES_BUCKETS];
    for p in &inputs.metrics {
        if p.name != name || !keep(p) || !(start..=inputs.now_ms).contains(&p.timestamp_ms) {
            continue;
        }
        let idx = ((p.timestamp_ms - start) as usize * SERIES_BUCKETS / WINDOW_MS as usize)
            .min(SERIES_BUCKETS - 1);
        if buckets[idx].is_none_or(|(at, _)| p.timestamp_ms >= at) {
            buckets[idx] = Some((p.timestamp_ms, (p.value * scale).max(0.0) as u64));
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
