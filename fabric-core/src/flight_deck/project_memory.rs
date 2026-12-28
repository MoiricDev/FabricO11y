//! Row 2: VRAM, host RAM and NVMe, with the `edge-flash-zero` write watch.

use super::format::{MIB, bytes, disk_rate, grouped, mib, micros, percent};
use super::project::{Findings, ram_used_mib, vram, vram_health};
use super::sample::{DiskSample, FlightDeckSample};
use super::view::{DetailGroup, Field, Gauge, Health, PowerState, Section, Tone, Trend};
use super::{HOST_RAM_CAP_BYTES, IDLE_WRITE_LIMIT_BYTES_PER_S, SERVING_VRAM_FLOOR_MIB};
use crate::conventions::{ENGRAM_NVME_PREFETCH_US, ENGRAM_OVERLAP_HIDDEN_PCT};
use crate::edge_hud::MIN_SERVING_VRAM_RESERVE_MIB;

/// Memory pressure stall share worth a warning (`10%` of the last ten seconds).
const MEMORY_PSI_WARN_BPS: u32 = 1_000;

/// Shortest window the write watch judges. One flush can fill a shorter one.
const MIN_WRITE_WINDOW_S: u32 = 10;

fn flash_watch(disk: Option<&DiskSample>, state: PowerState, findings: &mut Findings) -> Field {
    let Some(rate) = disk
        .filter(|disk| disk.window_s >= MIN_WRITE_WINDOW_S)
        .and_then(|disk| disk.window_write_bytes_per_s)
    else {
        return Field::toned("flash watch", "measuring".into(), Tone::Muted);
    };
    if state != PowerState::IdleParked {
        return Field::toned("flash watch", "in use".into(), Tone::Muted);
    }
    if rate < IDLE_WRITE_LIMIT_BYTES_PER_S {
        return Field::toned("flash watch", "clean".into(), Tone::Good);
    }
    findings.add(
        Health::Warn,
        format!(
            "edge-flash-zero is broken: idle, yet writing {} to NVMe.",
            disk_rate(rate)
        ),
    );
    Field::toned("flash watch", "writing".into(), Tone::Warn)
}

fn vram_gauge(sample: &FlightDeckSample, findings: &mut Findings) -> Option<Gauge> {
    let (used, total) = vram(sample)?;
    let free = total.saturating_sub(used);
    let health = vram_health(used, total);
    match health {
        Health::Crit => findings.add(
            health,
            format!(
                "Only {} of VRAM is free, inside the {} reserve.",
                mib(free),
                mib(MIN_SERVING_VRAM_RESERVE_MIB)
            ),
        ),
        Health::Warn => findings.add(
            health,
            format!(
                "{} of VRAM is free, under the {} floor.",
                mib(free),
                mib(SERVING_VRAM_FLOOR_MIB)
            ),
        ),
        _ => {}
    }
    Some(Gauge {
        label: "vram".into(),
        used,
        total,
        floor: SERVING_VRAM_FLOOR_MIB,
        reserve: MIN_SERVING_VRAM_RESERVE_MIB,
        caption: format!("{} free", mib(free)),
        health,
    })
}

pub(super) fn project(sample: &FlightDeckSample, state: PowerState) -> Section {
    let now = sample.now_unix_ms;
    let signals = &sample.signals;
    let memory = &sample.memory;
    let nvme = sample
        .disks
        .iter()
        .find(|disk| disk.name.starts_with("nvme"));
    let mut findings = Findings::new();

    let gauge = vram_gauge(sample, &mut findings);
    if gauge.is_none() && !sample.gpu.as_ref().is_some_and(|gpu| gpu.asleep) {
        findings.add(Health::NoData, "VRAM use can't be read.");
    }
    let watch = flash_watch(nvme, state, &mut findings);

    let ram_used = ram_used_mib(sample);
    if ram_used.is_some_and(|used| used * MIB > HOST_RAM_CAP_BYTES) {
        findings.add(
            Health::Warn,
            format!(
                "Host RAM use is over the {} cap.",
                bytes(HOST_RAM_CAP_BYTES)
            ),
        );
    }
    if let (Some(total), Some(available)) = (memory.total_bytes, memory.available_bytes)
        && available < total / 20
    {
        findings.add(
            Health::Crit,
            format!("Host RAM is nearly gone: {} left.", bytes(available)),
        );
    }
    if let Some(psi) = memory.psi
        && psi.memory_avg10_bps >= MEMORY_PSI_WARN_BPS
    {
        findings.add(
            Health::Warn,
            format!(
                "Programs wait on memory {} of the time.",
                percent(psi.memory_avg10_bps)
            ),
        );
    }
    let calm = match state {
        PowerState::IdleParked => "VRAM is empty and the drive is quiet.",
        _ => "Every tier has room.",
    };
    let (health, headline, notes) = findings.conclude((Health::Ok, calm.into()));

    let rate = |value: Option<u64>| value.map(disk_rate);
    let psi = |pick: fn(super::PsiSample) -> (u32, u32)| {
        memory.psi.map(|sample| {
            let (short, long) = pick(sample);
            format!("{} {}", percent(short), percent(long))
        })
    };
    let zram = match (memory.zram_orig_bytes, memory.zram_compr_bytes) {
        (Some(orig), Some(compr)) if compr > 0 => {
            Some(format!("{:.2}x", orig as f64 / compr as f64))
        }
        (Some(_), Some(_)) => Some("empty".into()),
        _ => None,
    };
    let write_window = nvme.and_then(|disk| {
        disk.window_write_bytes_per_s
            .map(|rate| format!("{} over {}s", disk_rate(rate), disk.window_s))
    });
    let cold = signals.count("t2_nvme_cold_fetches", now);
    let skipped = signals.count("t2_queue_slack_skipped", now);
    let skip_share = match (cold, skipped) {
        (Some(cold), Some(skipped)) if cold + skipped > 0 => {
            u32::try_from(skipped * 10_000 / (cold + skipped)).ok()
        }
        _ => None,
    };

    let fields = vec![
        watch,
        Field::new(
            "nvme write",
            rate(nvme.and_then(|disk| disk.write_bytes_per_s)),
        ),
        Field::new(
            "nvme read",
            rate(nvme.and_then(|disk| disk.read_bytes_per_s)),
        ),
        Field::new("ram used", ram_used.map(|used| bytes(used * MIB))),
        Field::new("ram free", memory.available_bytes.map(bytes)),
        Field::new("zram", zram),
        Field::new("swap used", memory.swap_used_bytes.map(bytes)),
        Field::new(
            "mem stall",
            psi(|p| (p.memory_avg10_bps, p.memory_avg60_bps)),
        ),
        Field::new("io stall", psi(|p| (p.io_avg10_bps, p.io_avg60_bps))),
        Field::new("cpu stall", psi(|p| (p.cpu_avg10_bps, p.cpu_avg60_bps))),
        Field::new("cold reads", cold.map(grouped)),
        Field::new("slack skip", skip_share.map(percent)),
        Field::new(
            "prefetch",
            signals.count(ENGRAM_NVME_PREFETCH_US, now).map(micros),
        ),
        Field::new(
            "io hidden",
            signals
                .number(ENGRAM_OVERLAP_HIDDEN_PCT, now)
                .map(|pct| format!("{pct:.1}%")),
        ),
    ];

    let mut detail = vec![DetailGroup {
        title: "Host RAM".into(),
        fields: vec![
            Field::new("total", memory.total_bytes.map(bytes)),
            Field::new("cap", Some(bytes(HOST_RAM_CAP_BYTES))),
            Field::new("swap size", memory.swap_total_bytes.map(bytes)),
            Field::new("zram holds", memory.zram_orig_bytes.map(bytes)),
            Field::new("zram costs", memory.zram_compr_bytes.map(bytes)),
            Field::new("kv ring", signals.count("t1_kv_ring_bytes", now).map(bytes)),
        ],
    }];
    for disk in &sample.disks {
        detail.push(DetailGroup {
            title: match &disk.model {
                Some(model) => {
                    crate::sanitize_terminal_text(&format!("Disk {} ({model})", disk.name))
                }
                None => format!("Disk {}", disk.name),
            },
            fields: vec![
                Field::new("write", rate(disk.write_bytes_per_s)),
                Field::new("read", rate(disk.read_bytes_per_s)),
                Field::new("write iops", disk.write_iops.map(grouped)),
                Field::new("read iops", disk.read_iops.map(grouped)),
            ],
        });
    }
    let mut watch_fields = vec![Field::new("nvme mean", write_window)];
    watch_fields.extend(
        sample
            .collector
            .writers
            .iter()
            .map(|writer| Field::new(&writer.name, Some(disk_rate(writer.write_bytes_per_s)))),
    );
    detail.push(DetailGroup {
        title: "Who is writing".into(),
        fields: watch_fields,
    });
    detail.push(DetailGroup {
        title: "Mounts".into(),
        fields: sample
            .mounts
            .iter()
            .map(|mount| {
                Field::new(
                    &mount.path,
                    Some(format!(
                        "{} of {}",
                        bytes(mount.used_bytes),
                        bytes(mount.total_bytes)
                    )),
                )
            })
            .collect(),
    });
    Section {
        title: "Memory",
        health,
        headline,
        notes,
        gauge,
        fields,
        trends: vec![
            Trend {
                label: "nvme write".into(),
                caption: "bytes a second".into(),
                series: sample.history.nvme_write_bytes_per_s.clone(),
            },
            Trend {
                label: "vram".into(),
                caption: "MiB used".into(),
                series: sample.history.vram_used_mib.clone(),
            },
        ],
        detail,
    }
}
