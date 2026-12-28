//! Row 1: GPU and CPU clocks, power and heat.

use super::EFFICIENT_GPU_CLOCK_MHZ;
use super::format::{age, bytes, joules, mhz, mib, percent, watts};
use super::project::{Findings, epp_short};
use super::sample::{CoreSample, FlightDeckSample};
use super::view::{DetailGroup, Field, Health, PowerState, Section, Tone, Trend};
use crate::conventions::{
    ACUMEN_L2_PERSIST_BYTES, ENERGY_JOULES_PER_TOKEN_UJ, ENERGY_JOULES_PER_WARRANT_UJ,
    HARDWARE_QUARANTINED_PAGES, HARDWARE_SYMPTOM, SILICON_PHASE,
};

/// GPU temperature worth a warning, a few degrees before this part throttles.
const HOT_GPU_C: u32 = 87;

const CLOCK_EVENTS: [(u64, &str, bool); 9] = [
    (0x40, "hardware thermal slowdown", true),
    (0x80, "power brake slowdown", true),
    (0x08, "hardware slowdown", true),
    (0x20, "software thermal slowdown", true),
    (0x04, "power cap", false),
    (0x02, "clock setting", false),
    (0x10, "sync boost", false),
    (0x100, "display clock", false),
    (0x01, "idle", false),
];

fn clock_event(bits: u64) -> (&'static str, bool) {
    CLOCK_EVENTS
        .iter()
        .find(|(bit, _, _)| bits & bit != 0)
        .map_or(("none", false), |(_, name, slow)| (*name, *slow))
}

fn busiest(cores: &[CoreSample]) -> Option<&CoreSample> {
    cores
        .iter()
        .filter(|core| core.util_bps.is_some())
        .max_by_key(|core| core.util_bps)
}

fn core_line(core: &CoreSample) -> String {
    format!(
        "{} {}",
        core.util_bps.map_or_else(|| "—".into(), percent),
        core.freq_mhz.map_or_else(|| "—".into(), mhz)
    )
}

pub(super) fn project(sample: &FlightDeckSample, state: PowerState) -> Section {
    let now = sample.now_unix_ms;
    let signals = &sample.signals;
    let gpu = sample.gpu.clone().unwrap_or_default();
    let cpu = &sample.cpu;
    let serving = state == PowerState::Serving;
    let mut findings = Findings::new();

    if sample.gpu.is_none() {
        let reason = sample.gpu_unavailable.as_deref().unwrap_or("no reading");
        findings.add(
            Health::NoData,
            format!(
                "The GPU can't be read: {}.",
                crate::sanitize_terminal_text(reason)
            ),
        );
    }
    let event = gpu.clock_event_bits.map(clock_event);
    if let Some((name, true)) = event {
        findings.add(Health::Warn, format!("The GPU is slowed by {name}."));
    }
    if let Some(temp) = gpu.temp_c.filter(|temp| *temp >= HOT_GPU_C) {
        findings.add(Health::Warn, format!("The GPU is at {temp}C."));
    }
    let epp_drift = serving && cpu.epp.as_deref().is_some_and(|epp| epp != "performance");
    if epp_drift {
        findings.add(
            Health::Warn,
            "EPP is not performance while serving, so PCIe can sleep: 4.45 not 6.67 GB/s.",
        );
    }
    let quarantined = signals.count(HARDWARE_QUARANTINED_PAGES, now);
    if quarantined.is_some_and(|pages| pages > 0) {
        findings.add(Health::Warn, "VRAM pages are quarantined.");
    }

    let calm = match (state, gpu.sm_clock_mhz) {
        (_, _) if gpu.asleep => (Health::Idle, "The GPU is powered down.".into()),
        (PowerState::IdleParked, _) => (Health::Idle, "Idle, with nothing loaded.".into()),
        (_, Some(clock)) if clock > EFFICIENT_GPU_CLOCK_MHZ => (
            Health::Ok,
            format!(
                "Running {} above the efficient clock.",
                mhz(clock - EFFICIENT_GPU_CLOCK_MHZ)
            ),
        ),
        _ => (Health::Ok, "Clocks, power and heat are normal.".into()),
    };
    let (health, headline, notes) = findings.conclude(calm);

    let energy = |key: &str| signals.count(key, now).map(joules);
    let turn_energy = ["turn_gpu_nvml_uj", "turn_cpu_rapl_uj"].map(|key| signals.count(key, now));
    let dual_rail = match turn_energy {
        [Some(gpu), Some(cpu)] if gpu > 0 && cpu > 0 => {
            Field::toned("dual rail", "verified".into(), Tone::Good)
        }
        [Some(_), Some(_)] => Field::toned("dual rail", "unverified".into(), Tone::Warn),
        _ => Field::new("dual rail", None),
    };
    let pcie = match (gpu.pcie_gen, gpu.pcie_width) {
        (Some(generation), Some(width)) => Some(format!("Gen{generation} x{width}")),
        _ => None,
    };
    let epp = Field {
        tone: if epp_drift { Tone::Warn } else { Tone::Normal },
        ..Field::new("cpu epp", cpu.epp.as_deref().map(|e| epp_short(e).into()))
    };
    let busy = busiest(&cpu.cores);

    let fields = vec![
        Field::new("gpu clock", gpu.sm_clock_mhz.map(mhz)),
        Field::new("gpu power", gpu.power_mw.map(|mw| watts(u64::from(mw)))),
        Field::new("gpu busy", gpu.util_pct.map(|pct| format!("{pct}%"))),
        Field::new("gpu temp", gpu.temp_c.map(|t| format!("{t}C"))),
        Field::new("cpu power", cpu.rapl_mw.map(|mw| watts(u64::from(mw)))),
        epp,
        Field::new("cpu busy", cpu.util_bps.map(percent)),
        Field::new("cpu temp", cpu.temp_c.map(|t| format!("{t}C"))),
        Field::new("held by", event.map(|(name, _)| name.to_owned())),
        Field::new("pcie", pcie),
        Field::new("J per token", energy(ENERGY_JOULES_PER_TOKEN_UJ)),
        dual_rail,
        Field::new("mem clock", gpu.mem_clock_mhz.map(mhz)),
        Field::new(
            "worst core",
            busy.map(|core| {
                format!(
                    "#{} {}",
                    core.id,
                    core.util_bps.map(percent).unwrap_or_default()
                )
            }),
        ),
        Field::new("J a warrant", energy(ENERGY_JOULES_PER_WARRANT_UJ)),
        Field::new("phase", signals.text(SILICON_PHASE, now)),
        Field::new("bar1", gpu.bar1_mib.map(mib)),
        Field::new(
            "l2 kept",
            signals.count(ACUMEN_L2_PERSIST_BYTES, now).map(bytes),
        ),
        Field::new("bad pages", quarantined.map(|pages| pages.to_string())),
    ];

    let rails = DetailGroup {
        title: "Energy".into(),
        fields: vec![
            Field::new("turn gpu", turn_energy[0].map(joules)),
            Field::new("turn cpu", turn_energy[1].map(joules)),
            Field::new("deck gpu", Some(joules(sample.energy.gpu_uj))),
            Field::new("deck cpu", Some(joules(sample.energy.cpu_uj))),
            Field::new(
                "deck time",
                Some(age(
                    i64::try_from(sample.energy.elapsed_s).unwrap_or(i64::MAX)
                )),
            ),
        ],
    };
    let hardware = DetailGroup {
        title: "Hardware".into(),
        fields: vec![
            Field::new("gpu", gpu.name.clone()),
            Field::new("cpu driver", cpu.driver.clone()),
            Field::new("symptom", signals.text(HARDWARE_SYMPTOM, now)),
            Field::new("best clock", Some(mhz(EFFICIENT_GPU_CLOCK_MHZ))),
        ],
    };
    let cores = DetailGroup {
        title: "CPU threads".into(),
        fields: cpu
            .cores
            .iter()
            .map(|core| Field::new(&format!("#{}", core.id), Some(core_line(core))))
            .collect(),
    };
    Section {
        title: "Silicon",
        health,
        headline,
        notes,
        gauge: None,
        fields,
        trends: vec![
            Trend {
                label: "power".into(),
                caption: "GPU and CPU together".into(),
                series: sample.history.total_mw.clone(),
            },
            Trend {
                label: "gpu busy".into(),
                caption: "percent".into(),
                series: sample.history.gpu_util_pct.clone(),
            },
        ],
        detail: vec![rails, hardware, cores],
    }
}
