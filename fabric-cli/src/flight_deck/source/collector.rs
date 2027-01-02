//! What the FabricO11y collector left on disk and offers on its socket.

use super::files::{describe, olap_footprint, parse_heartbeat, parse_state};
use super::rates::Counter;
use super::read_bounded;
use fabric::query::{LiveCursorRequest, LivePage};
use fabric_collect::{DaemonRequest, DaemonResponse, default_daemon_socket, query_daemon_socket};
use fabric_core::flight_deck::{
    CollectorSample, FlightDeckSample, LiveStateStatus, SignalSet, SignalValue, SpindleStatus,
    WriterSample,
};
use fabric_core::{HostSnapshot, StorageLayout};
use fabric_store::{ObservabilityBusStore, PersistedLiveState};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const MAX_LIVE_STATE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CHANGES_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PAGES: usize = 4;
const MAX_SIGNALS: usize = 512;
const SLOW_PERIOD: Duration = Duration::from_secs(30);
const RATE_WINDOW: Duration = Duration::from_secs(60);
/// The slice the collector runs in.
const OWN_SLICE: &str = "fabrico11y";
/// Labels that say where a metric came from rather than what it measured.
const ROUTING_LABELS: [&str; 4] = ["env", "service", "region", "perspective"];

pub(super) struct CollectorReader {
    data_dir: PathBuf,
    sockets: Vec<PathBuf>,
    state_file: Option<(SystemTime, u64)>,
    from_state: CollectorSample,
    slices: BTreeMap<String, (i64, u64)>,
    request: LiveCursorRequest,
    records: Counter,
    signals: SignalSet,
    slow_at: Option<Instant>,
}

impl CollectorReader {
    pub(super) fn new(data_dir: &Path) -> Self {
        let mut sockets = Vec::new();
        if let Ok(layout) = StorageLayout::new(data_dir) {
            sockets.push(default_daemon_socket(&layout));
            sockets.push(layout.state_dir().join("daemon.sock"));
            sockets.dedup();
        }
        Self {
            data_dir: data_dir.to_owned(),
            sockets,
            state_file: None,
            from_state: CollectorSample {
                data_dir: data_dir.display().to_string(),
                ..CollectorSample::default()
            },
            slices: BTreeMap::new(),
            request: fresh_request(),
            records: Counter::new(RATE_WINDOW),
            signals: SignalSet::default(),
            slow_at: None,
        }
    }

    pub(super) fn read_into(&mut self, sample: &mut FlightDeckSample, at: Instant) {
        self.read_live_state();
        if self
            .slow_at
            .is_none_or(|last| at.duration_since(last) >= SLOW_PERIOD)
        {
            self.slow_at = Some(at);
            self.read_slow();
        }
        let spindle = self.read_cursor(at);
        self.signals.retain_fresh(sample.now_unix_ms);
        sample.signals = self.signals.clone();
        sample.collector = CollectorSample {
            heartbeat_unix_s: self.heartbeat(),
            spindle,
            ..self.from_state.clone()
        };
    }

    fn heartbeat(&self) -> Option<i64> {
        [
            "heartbeat.epoch",
            "state/heartbeat.epoch",
            "watchdog_heartbeat.txt",
        ]
        .iter()
        .filter_map(|name| read_bounded(&self.data_dir.join(name), 64).ok())
        .filter_map(|bytes| parse_heartbeat(&String::from_utf8_lossy(&bytes)))
        .max()
    }

    /// Reads `live_state.json` when it changed. A failed read clears everything
    /// that came from the previous one.
    fn read_live_state(&mut self) {
        let path = self.data_dir.join("state/live_state.json");
        let stamp = fs::symlink_metadata(&path).and_then(|meta| Ok((meta.modified()?, meta.len())));
        if let Ok(stamp) = &stamp
            && self.state_file.as_ref() == Some(stamp)
        {
            return;
        }
        let state = stamp.as_ref().map_err(describe).and_then(|_| {
            read_bounded(&path, MAX_LIVE_STATE_BYTES)
                .as_deref()
                .map_err(describe)
                .and_then(parse_state)
        });
        self.state_file = stamp.ok();
        let empty = CollectorSample {
            data_dir: self.from_state.data_dir.clone(),
            olap_bytes: self.from_state.olap_bytes,
            olap_files: self.from_state.olap_files,
            changes: std::mem::take(&mut self.from_state.changes),
            ..CollectorSample::default()
        };
        self.from_state = match state {
            Ok(state) => self.describe_state(&state, empty),
            Err(status) => {
                self.slices.clear();
                CollectorSample {
                    live_state: status,
                    ..empty
                }
            }
        };
    }

    fn describe_state(
        &mut self,
        state: &PersistedLiveState,
        base: CollectorSample,
    ) -> CollectorSample {
        let snapshot = &state.snapshot;
        let mut writers = self.slice_writes(snapshot);
        writers.sort_by_key(|writer| std::cmp::Reverse(writer.write_bytes_per_s));
        let health = &snapshot.self_health;
        CollectorSample {
            live_state: LiveStateStatus::Read {
                updated_at_unix_ms: state.updated_at_unix_ms,
            },
            rss_bytes: Some(health.rss_bytes),
            open_fds: Some(health.open_fds),
            dropped_events: Some(health.dropped_events_total),
            shedding: Some(health.self_shedding_active),
            write_bytes_per_s: writers
                .iter()
                .find(|writer| writer.name.contains(OWN_SLICE))
                .map(|writer| writer.write_bytes_per_s),
            acumen_running: snapshot
                .processes
                .iter()
                .any(|process| process.comm.starts_with("acumen")),
            writers,
            ..base
        }
    }

    /// Write rate per slice between this snapshot and the previous one.
    fn slice_writes(&mut self, snapshot: &HostSnapshot) -> Vec<WriterSample> {
        let now = snapshot.timestamp_unix_ms;
        let mut seen = BTreeMap::new();
        let mut writers = Vec::new();
        for slice in &snapshot.slices {
            let written = slice.io_write_bytes;
            if let Some((then, before)) = self.slices.get(&slice.slice_name)
                && let (Some(bytes), Ok(ms @ 1..)) =
                    (written.checked_sub(*before), u64::try_from(now - then))
            {
                writers.push(WriterSample {
                    name: slice.slice_name.clone(),
                    write_bytes_per_s: bytes.saturating_mul(1_000) / ms,
                });
            }
            seen.insert(slice.slice_name.clone(), (now, written));
        }
        self.slices = seen;
        writers
    }

    /// Change annotations and the Parquet footprint, which move slowly.
    fn read_slow(&mut self) {
        let small = fs::symlink_metadata(self.data_dir.join("change_annotations.jsonl"))
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_CHANGES_BYTES);
        self.from_state.changes = small
            .then(|| ObservabilityBusStore::new(&self.data_dir).load_bus().ok())
            .flatten()
            .map(|bus| bus.all().to_vec())
            .unwrap_or_default();
        let footprint = olap_footprint(&self.data_dir.join("olap"));
        self.from_state.olap_bytes = footprint.map(|(bytes, _)| bytes);
        self.from_state.olap_files = footprint.map(|(_, files)| files);
    }

    /// Follows the daemon's live metric cursor.
    fn read_cursor(&mut self, at: Instant) -> SpindleStatus {
        let mut gap = None;
        let mut observed_through = 0;
        for _ in 0..MAX_PAGES {
            let page = match self.page() {
                Ok(page) => page,
                Err(status) => {
                    self.request = fresh_request();
                    self.records.clear();
                    return status;
                }
            };
            // The first page always starts before the retained window.
            if self.request.origin.is_some() && page.gap {
                gap = page.gap_reason.map(|reason| format!("{reason:?}"));
            }
            for entry in &page.entries {
                let point = &entry.point;
                self.record(
                    &point.name,
                    point.value,
                    &point.labels_json,
                    point.timestamp_ms,
                );
            }
            observed_through = page.observed_through;
            self.request.origin = Some(page.origin);
            self.request.epoch = Some(page.epoch);
            self.request.after = page.next_after;
            if page.next_after >= observed_through {
                break;
            }
        }
        self.records.push(at, observed_through);
        SpindleStatus::Live {
            observed_through,
            records_per_min: self.records.per_minute(),
            gap,
        }
    }

    fn page(&self) -> Result<LivePage, SpindleStatus> {
        let request = DaemonRequest::LiveMetricsV1 {
            origin: self.request.origin.clone(),
            epoch: self.request.epoch.clone(),
            after: self.request.after,
            count: self.request.count,
            max_bytes: self.request.max_bytes,
        };
        let reply = self
            .sockets
            .iter()
            .find_map(|socket| query_daemon_socket(socket, &request));
        match reply {
            Some(DaemonResponse::LiveMetricsV1(page)) => page
                .validate_for(&self.request)
                .map(|()| page)
                .map_err(|error| SpindleStatus::Off(error.into())),
            Some(DaemonResponse::Error { message }) => Err(SpindleStatus::Off(message)),
            Some(_) => Err(SpindleStatus::Off("unexpected reply".into())),
            None => Err(SpindleStatus::Unreachable),
        }
    }

    /// Stores a metric and the readings that travel as its labels.
    fn record(&mut self, name: &str, value: f64, labels_json: &str, at: i64) {
        if self.signals.iter().count() >= MAX_SIGNALS {
            return;
        }
        self.signals.record(name, SignalValue::Number(value), at);
        let Ok(Value::Object(labels)) = serde_json::from_str(labels_json) else {
            return;
        };
        let nested = labels.get("labels").and_then(Value::as_object);
        for (key, value) in labels.iter().chain(nested.into_iter().flatten()) {
            if ROUTING_LABELS.contains(&key.as_str()) || key == name {
                continue;
            }
            let value = match value {
                Value::String(text) if !text.is_empty() => SignalValue::Text(text.clone()),
                Value::Number(number) => match number.as_f64() {
                    Some(number) => SignalValue::Number(number),
                    None => continue,
                },
                Value::Bool(flag) => SignalValue::Text(flag.to_string()),
                _ => continue,
            };
            self.signals.record(key, value, at);
        }
    }
}

const fn fresh_request() -> LiveCursorRequest {
    LiveCursorRequest {
        origin: None,
        epoch: None,
        after: 0,
        count: 64,
        max_bytes: 32 * 1024,
    }
}
