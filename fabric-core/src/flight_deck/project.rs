//! Assembles the flight deck view and the readings shared by its sections.

use super::format::{MIB, grouped, mhz, watts};
use super::sample::{BindObservation, FlightDeckSample};
use super::view::{Field, FlightDeckView, Health, PowerState, Tone, TopStrip};
use super::{
    EFFICIENT_GPU_CLOCK_MHZ, SERVING_VRAM_FLOOR_MIB, project_custody, project_inference,
    project_memory, project_o11y, project_silicon,
};
use crate::conventions::{
    ACUMEN_SPEC_ACCEPT_LEN, AI_INFERENCE_KV_CACHE_UTILIZATION, AI_INFERENCE_TPOT_MS,
    AI_INFERENCE_TTFT_MS,
};
use crate::edge_hud::{
    ApplianceState, EdgeHudProjection, EdgeHudSessionTelemetry, MIN_SERVING_VRAM_RESERVE_MIB,
    MeshBindScope, project_edge_hud_session,
};

/// Findings collected while a section is projected.
pub(super) struct Findings {
    items: Vec<(Health, String)>,
}

impl Findings {
    pub(super) const fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub(super) fn add(&mut self, health: Health, message: impl Into<String>) {
        self.items.push((health, message.into()));
    }

    /// Splits into the section health, its headline and the remaining notes.
    /// `calm` applies when nothing was found.
    pub(super) fn conclude(mut self, calm: (Health, String)) -> (Health, String, Vec<String>) {
        self.items.sort_by_key(|item| std::cmp::Reverse(item.0));
        let mut items = self.items.into_iter();
        let (health, headline) = items.next().unwrap_or(calm);
        (health, headline, items.map(|(_, note)| note).collect())
    }
}

/// Classifies VRAM use: parked is fine, otherwise the free amount decides.
pub(super) const fn vram_health(used_mib: u64, total_mib: u64) -> Health {
    let free = total_mib.saturating_sub(used_mib);
    if used_mib == 0 || free >= SERVING_VRAM_FLOOR_MIB {
        Health::Ok
    } else if free >= MIN_SERVING_VRAM_RESERVE_MIB {
        Health::Warn
    } else {
        Health::Crit
    }
}

pub(super) fn vram(sample: &FlightDeckSample) -> Option<(u64, u64)> {
    let gpu = sample.gpu.as_ref()?;
    Some((gpu.vram_used_mib?, gpu.vram_total_mib?))
}

fn power_state(sample: &FlightDeckSample) -> PowerState {
    let Some(gpu) = &sample.gpu else {
        return PowerState::Unknown;
    };
    if gpu.asleep {
        return PowerState::IdleParked;
    }
    let now = sample.now_unix_ms;
    let inferring = [
        AI_INFERENCE_TTFT_MS,
        AI_INFERENCE_TPOT_MS,
        AI_INFERENCE_KV_CACHE_UTILIZATION,
        "ttft_us",
    ]
    .iter()
    .any(|key| sample.signals.number(key, now).is_some());
    match gpu.vram_used_mib {
        None => PowerState::Unknown,
        Some(0) => PowerState::IdleParked,
        Some(_) if inferring || sample.collector.acumen_running => PowerState::Serving,
        Some(_) => PowerState::VramHeld,
    }
}

pub(super) fn ttft_us(sample: &FlightDeckSample) -> Option<u64> {
    let now = sample.now_unix_ms;
    sample.signals.count("ttft_us", now).or_else(|| {
        sample
            .signals
            .number(AI_INFERENCE_TTFT_MS, now)
            .filter(|ms| *ms >= 0.0)
            .map(|ms| (ms * 1_000.0).round() as u64)
    })
}

/// Accepted draft tokens per step, in millionths.
pub(super) fn draft_tau_micro(sample: &FlightDeckSample) -> Option<u64> {
    let now = sample.now_unix_ms;
    sample
        .signals
        .count("draft_accepted_tau_micro", now)
        .or_else(|| {
            sample
                .signals
                .number(ACUMEN_SPEC_ACCEPT_LEN, now)
                .filter(|tau| *tau >= 0.0)
                .map(|tau| (tau * 1e6).round() as u64)
        })
}

pub(super) fn ram_used_mib(sample: &FlightDeckSample) -> Option<u64> {
    let memory = &sample.memory;
    Some(memory.total_bytes?.saturating_sub(memory.available_bytes?) / MIB)
}

/// Builds the canonical edge HUD input. Parked turns have no counters, so those
/// are zero by definition. While serving, one missing input means no projection.
fn edge_hud_telemetry(
    sample: &FlightDeckSample,
    state: PowerState,
) -> Option<EdgeHudSessionTelemetry> {
    let (used, total) = vram(sample)?;
    let now = sample.now_unix_ms;
    let appliance_state = match state {
        PowerState::Serving => ApplianceState::Serving,
        PowerState::IdleParked => ApplianceState::IdleParked,
        PowerState::VramHeld | PowerState::Unknown => return None,
    };
    let parked = appliance_state == ApplianceState::IdleParked;
    let turn = |value: Option<u64>| if parked { Some(0) } else { value };
    let count = |key: &str| turn(sample.signals.count(key, now));
    let mesh_bind_scope = match sample.network.bind {
        BindObservation::AuthenticatedMesh => MeshBindScope::AuthenticatedMesh,
        BindObservation::Loopback => MeshBindScope::Loopback,
        BindObservation::NotListening if parked => MeshBindScope::Loopback,
        _ => return None,
    };
    Some(EdgeHudSessionTelemetry {
        appliance_state,
        t0_vram_used_mib: used,
        t0_vram_total_mib: total,
        t1_ram_used_mib: ram_used_mib(sample)?,
        t2_nvme_cold_fetches: count("t2_nvme_cold_fetches")?,
        t2_queue_slack_skipped: count("t2_queue_slack_skipped")?,
        draft_accepted_tau_micro: turn(draft_tau_micro(sample))?,
        active_capsule_epoch: count("active_capsule_epoch")?,
        ttft_us: turn(ttft_us(sample))?,
        inter_burst_p50_us: count("inter_burst_p50_us")?,
        gpu_nvml_mw: sample.gpu.as_ref()?.power_mw?,
        cpu_rapl_mw: sample.cpu.rapl_mw?,
        turn_gpu_nvml_uj: count("turn_gpu_nvml_uj")?,
        turn_cpu_rapl_uj: count("turn_cpu_rapl_uj")?,
        mesh_bind_scope,
    })
}

pub(super) fn epp_short(epp: &str) -> &str {
    match epp {
        "performance" => "perf",
        "balance_performance" => "bal_perf",
        "balance_power" => "bal_power",
        other => other,
    }
}

fn power_line(sample: &FlightDeckSample) -> String {
    let gpu = sample.gpu.as_ref().and_then(|gpu| gpu.power_mw);
    match (gpu, sample.cpu.rapl_mw) {
        (Some(gpu), Some(cpu)) => {
            let (gpu, cpu) = (u64::from(gpu), u64::from(cpu));
            format!(
                "{} = GPU {} + CPU {}",
                watts(gpu + cpu),
                watts(gpu),
                watts(cpu)
            )
        }
        (Some(gpu), None) => format!("GPU {}, CPU not readable", watts(u64::from(gpu))),
        (None, Some(cpu)) => format!("CPU {}, GPU not readable", watts(u64::from(cpu))),
        (None, None) => "power not readable".into(),
    }
}

fn top_strip(sample: &FlightDeckSample, state: PowerState, watchdog: Field) -> TopStrip {
    let gpu = sample.gpu.as_ref();
    let clock = gpu.and_then(|gpu| gpu.sm_clock_mhz).map(|now| {
        if state == PowerState::Serving {
            format!(
                "{}/{}",
                grouped(u64::from(now)),
                mhz(EFFICIENT_GPU_CLOCK_MHZ)
            )
        } else {
            mhz(now)
        }
    });
    let vram = match vram(sample) {
        Some((used, total)) => {
            let health = vram_health(used, total);
            Field::toned(
                "vram",
                format!("{used}/{total} MiB {}", health.badge()),
                health.into(),
            )
        }
        None if gpu.is_some_and(|gpu| gpu.asleep) => {
            Field::toned("vram", "GPU asleep".into(), Tone::Muted)
        }
        None => Field::new("vram", None),
    };
    TopStrip {
        host: crate::sanitize_terminal_text(sample.hostname.as_deref().unwrap_or("unknown host")),
        state,
        demo: sample.demo,
        power: power_line(sample),
        readings: vec![
            Field::new("gpu", clock),
            Field::new(
                "at",
                gpu.and_then(|gpu| gpu.temp_c).map(|t| format!("{t}C")),
            ),
            vram,
            Field::new(
                "epp",
                sample
                    .cpu
                    .epp
                    .as_deref()
                    .map(|epp| epp_short(epp).to_owned()),
            ),
            watchdog,
        ],
    }
}

/// Projects one sample into the view (`O(S)` in the number of readings).
#[must_use]
pub fn project_flight_deck(sample: &FlightDeckSample) -> FlightDeckView {
    let state = power_state(sample);
    let projection: Option<Result<EdgeHudProjection, _>> =
        edge_hud_telemetry(sample, state).map(|t| project_edge_hud_session(&t));
    let projection_field = match &projection {
        Some(Ok(p)) => Field::new(
            "projection",
            Some(super::format::short_hash(&p.projection_sha256)),
        ),
        Some(Err(error)) => Field::toned("projection", error.code().into(), Tone::Warn),
        None => Field::new("projection", None),
    };
    let projection = projection.and_then(Result::ok);
    let (o11y, watchdog) = project_o11y::project(sample, projection_field, projection.as_ref());
    FlightDeckView {
        top: top_strip(sample, state, watchdog),
        sections: vec![
            project_silicon::project(sample, state),
            project_memory::project(sample, state),
            project_inference::project(sample, state),
            project_custody::project(sample, state),
            o11y,
        ],
        projection,
    }
}
