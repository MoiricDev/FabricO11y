//! Row 5: whether the collector behind this deck can be believed.

use super::format::{age, bytes, decimal, disk_rate, grouped};
use super::project::Findings;
use super::sample::{FlightDeckSample, LiveStateStatus, SignalValue, SpindleStatus};
use super::view::{DetailGroup, Field, Health, Section, Tone};
use crate::edge_hud::EdgeHudProjection;
use crate::observability::{WatchdogEvaluator, WatchdogState};

fn liveness(last_s: Option<i64>, now_s: i64) -> Health {
    match WatchdogEvaluator::evaluate(last_s, now_s, 0).state {
        WatchdogState::Healthy => Health::Ok,
        WatchdogState::Degraded => Health::Warn,
        WatchdogState::OutOfBandPage => Health::Crit,
    }
}

fn aged(label: &str, last_s: Option<i64>, now_s: i64) -> Field {
    let health = liveness(last_s, now_s);
    match last_s {
        Some(last_s) => Field::toned(
            label,
            format!("{} {}", age(now_s - last_s), health.badge()),
            health.into(),
        ),
        None => Field::toned(label, format!("none {}", health.badge()), health.into()),
    }
}

/// Returns the section and the watchdog reading repeated in the top strip.
pub(super) fn project(
    sample: &FlightDeckSample,
    projection: Field,
    full: Option<&EdgeHudProjection>,
) -> (Section, Field) {
    let now_s = sample.now_unix_ms.div_euclid(1_000);
    let collector = &sample.collector;
    let mut findings = Findings::new();

    let beat = collector.heartbeat_unix_s;
    match (liveness(beat, now_s), beat) {
        (Health::Ok, _) => {}
        (health, Some(beat)) => findings.add(
            health,
            format!("STALE: the last heartbeat was {} ago.", age(now_s - beat)),
        ),
        (health, None) => findings.add(health, "No collector heartbeat was found."),
    }
    let live_state = match &collector.live_state {
        LiveStateStatus::Read { updated_at_unix_ms } => {
            let updated_s = updated_at_unix_ms.div_euclid(1_000);
            let health = liveness(Some(updated_s), now_s);
            if health != Health::Ok {
                findings.add(
                    health,
                    format!("STALE: live_state.json is {} old.", age(now_s - updated_s)),
                );
            }
            aged("live state", Some(updated_s), now_s)
        }
        LiveStateStatus::Missing => {
            findings.add(Health::Crit, "live_state.json is missing.");
            Field::toned("live state", "missing".into(), Tone::Bad)
        }
        LiveStateStatus::Unreadable(reason) => {
            findings.add(
                Health::Crit,
                format!(
                    "live_state.json can't be read: {}.",
                    crate::sanitize_terminal_text(reason)
                ),
            );
            Field::toned("live state", "corrupt".into(), Tone::Bad)
        }
    };
    if collector.shedding == Some(true) {
        findings.add(Health::Warn, "The collector is shedding load.");
    }
    let (spindle, records) = match &collector.spindle {
        SpindleStatus::Unreachable => (
            Field::toned("spindle", "no answer".into(), Tone::Muted),
            None,
        ),
        SpindleStatus::Off(_) => (Field::toned("spindle", "off".into(), Tone::Muted), None),
        SpindleStatus::Live { gap: Some(_), .. } => {
            (Field::toned("spindle", "gap".into(), Tone::Warn), None)
        }
        SpindleStatus::Live {
            records_per_min, ..
        } => (
            Field::toned("spindle", "live".into(), Tone::Good),
            *records_per_min,
        ),
    };
    let (health, headline, notes) =
        findings.conclude((Health::Ok, "The collector is fresh.".into()));

    let dropped = Field {
        tone: match collector.dropped_events {
            Some(0) => Tone::Normal,
            Some(_) => Tone::Warn,
            None => Tone::Muted,
        },
        ..Field::new("dropped", collector.dropped_events.map(grouped))
    };
    let fields = vec![
        aged("heartbeat", beat, now_s),
        live_state,
        spindle,
        Field::new("own writes", collector.write_bytes_per_s.map(disk_rate)),
        dropped,
        Field::new("history", collector.olap_bytes.map(bytes)),
        projection,
        Field::new("records", records.map(|n| format!("{}/min", grouped(n)))),
        Field::new("own ram", collector.rss_bytes.map(bytes)),
        Field::new("open files", collector.open_fds.map(|n| n.to_string())),
    ];

    let mut store = vec![
        Field::new("data dir", Some(collector.data_dir.clone())),
        Field::new("parquet", collector.olap_files.map(grouped)),
    ];
    match &collector.spindle {
        SpindleStatus::Live {
            observed_through,
            gap,
            ..
        } => {
            store.push(Field::new("last record", Some(grouped(*observed_through))));
            if let Some(gap) = gap {
                store.push(Field::toned("gap", gap.clone(), Tone::Warn));
            }
        }
        SpindleStatus::Off(reason) => store.push(Field::new("spindle", Some(reason.clone()))),
        SpindleStatus::Unreachable => {}
    }
    let mut detail = vec![DetailGroup {
        title: "Collector".into(),
        fields: store,
    }];
    if let Some(full) = full {
        detail.push(DetailGroup {
            title: "Edge HUD projection".into(),
            fields: vec![
                Field::new("state", Some(full.appliance_state.to_string())),
                Field::new("scope", Some(full.mesh_bind_scope.to_string())),
                Field::new("sha256", Some(full.projection_sha256.clone())),
                Field::new("text sha256", Some(full.hud_text_sha256.clone())),
            ],
        });
    }
    detail.push(DetailGroup {
        title: "Recent changes".into(),
        fields: collector
            .changes
            .iter()
            .rev()
            .take(8)
            .map(|change| {
                Field::new(
                    change.timestamp_utc.get(11..19).unwrap_or("change"),
                    Some(format!("{} {}", change.artifact_ref, change.summary)),
                )
            })
            .collect(),
    });
    detail.push(DetailGroup {
        title: "Recent Spindle signals".into(),
        fields: sample
            .signals
            .iter()
            .map(|(key, reading)| {
                let value = match &reading.value {
                    SignalValue::Number(n) => decimal(*n, 4),
                    SignalValue::Text(text) => text.clone(),
                };
                Field::new(
                    &crate::sanitize_terminal_text(key),
                    Some(format!(
                        "{value}, {} ago",
                        age((sample.now_unix_ms - reading.at_unix_ms) / 1_000)
                    )),
                )
            })
            .collect(),
    });
    (
        Section {
            title: "Collector",
            health,
            headline,
            notes,
            gauge: None,
            fields,
            trends: Vec::new(),
            detail,
        },
        aged("watchdog", beat, now_s),
    )
}
