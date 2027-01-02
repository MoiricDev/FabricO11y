//! Row 3: Acumen's decode speed, routing and cache.

use super::format::{decimal, grouped, micros, percent, short_hash};
use super::project::{Findings, draft_tau_micro, ttft_us};
use super::sample::FlightDeckSample;
use super::view::{DetailGroup, Field, Health, PowerState, Section};
use crate::conventions::{
    ACUMEN_D8_HASH, ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM, ACUMEN_LORA_SHA256,
    ACUMEN_QUEST_KV_RATIO_PPM, ACUMEN_ROUTER_DISPERSION_PPM, ACUMEN_T0_HITS, ACUMEN_T1_HITS,
    ACUMEN_T2_HITS, ACUMEN_TOP32_ENTROPY_UNATS, ACUMEN_VSA_CYCLE_Q16,
    AI_INFERENCE_KV_CACHE_UTILIZATION, AI_INFERENCE_QUEUE_WAIT_MS, AI_INFERENCE_TPOT_MS,
};

fn section(health: Health, headline: String) -> Section {
    Section {
        title: "Inference",
        health,
        headline,
        notes: Vec::new(),
        gauge: None,
        fields: Vec::new(),
        trends: Vec::new(),
        detail: Vec::new(),
    }
}

pub(super) fn project(sample: &FlightDeckSample, state: PowerState) -> Section {
    match state {
        PowerState::IdleParked => {
            return section(Health::Idle, "IDLE PARKED · 0 MiB VRAM".into());
        }
        PowerState::Unknown => {
            return section(
                Health::NoData,
                "No GPU reading, so serving can't be confirmed.".into(),
            );
        }
        PowerState::VramHeld => {
            return section(
                Health::Warn,
                "Something holds VRAM, but Acumen isn't reporting.".into(),
            );
        }
        PowerState::Serving => {}
    }

    let now = sample.now_unix_ms;
    let signals = &sample.signals;
    let number = |key: &str| signals.number(key, now);
    let count = |key: &str| signals.count(key, now);
    let ppm = |key: &str| {
        count(key)
            .and_then(|ppm| u32::try_from(ppm / 100).ok())
            .map(percent)
    };
    let ms = |key: &str| number(key).map(|ms| format!("{} ms", decimal(ms, 1)));
    let hits = [ACUMEN_T0_HITS, ACUMEN_T1_HITS, ACUMEN_T2_HITS].map(count);
    let tier_hits = hits
        .iter()
        .any(Option::is_some)
        .then(|| hits.map(|hit| hit.map_or_else(|| "—".into(), |n| n.to_string())))
        .map(|parts| parts.join("/"));
    let hash = |key: &str| signals.text(key, now).map(|hash| short_hash(&hash));
    let ttft = ttft_us(sample);

    let mut findings = Findings::new();
    if ttft.is_none() && number(AI_INFERENCE_TPOT_MS).is_none() {
        findings.add(
            Health::NoData,
            "Acumen is running, but no recent turn has been reported.",
        );
    }
    let calm = signals.text("model_id", now).map_or_else(
        || "Serving.".to_owned(),
        |model| format!("Serving {}.", crate::sanitize_terminal_text(&model)),
    );
    let (health, headline, notes) = findings.conclude((Health::Ok, calm));

    let fields = vec![
        Field::new("first token", ttft.map(micros)),
        Field::new("per token", ms(AI_INFERENCE_TPOT_MS)),
        Field::new("queue wait", ms(AI_INFERENCE_QUEUE_WAIT_MS)),
        Field::new(
            "draft tau",
            draft_tau_micro(sample).map(|tau| format!("{:.2}", tau as f64 / 1e6)),
        ),
        Field::new("t0/t1/t2", tier_hits),
        Field::new(
            "kv in use",
            number(AI_INFERENCE_KV_CACHE_UTILIZATION).map(|share| format!("{:.1}%", share * 100.0)),
        ),
        Field::new("burst p50", count("inter_burst_p50_us").map(micros)),
        Field::new("t0 fast", ppm(ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM)),
        Field::new("kv ratio", ppm(ACUMEN_QUEST_KV_RATIO_PPM)),
        Field::new("toploc d8", hash(ACUMEN_D8_HASH)),
        Field::new("lora", hash(ACUMEN_LORA_SHA256)),
        Field::new("epoch", count("active_capsule_epoch").map(grouped)),
        Field::new(
            "entropy",
            number(ACUMEN_TOP32_ENTROPY_UNATS).map(|unats| format!("{} unats", decimal(unats, 0))),
        ),
        Field::new("dispersion", ppm(ACUMEN_ROUTER_DISPERSION_PPM)),
        Field::new(
            "vsa cycle",
            number(ACUMEN_VSA_CYCLE_Q16).map(|q16| decimal(q16 / 65_536.0, 3)),
        ),
    ];
    // Slots Acumen's next cache modes will fill. They read as a dash until then.
    let cache = DetailGroup {
        title: "Cache modes".into(),
        fields: vec![
            Field::new("mode", signals.text("kv_cache_mode", now)),
            Field::new("zone 2.5", count("zone25_mounted_packets").map(grouped)),
            Field::new(
                "bits each",
                number("bits_per_elem").map(|bits| decimal(bits, 2)),
            ),
            Field::new(
                "knee margin",
                count("knee_margin_bps").map(|bps| format!("{bps} bps")),
            ),
            Field::new("conformal", signals.text("conformal_alert_state", now)),
        ],
    };
    Section {
        health,
        notes,
        fields,
        detail: vec![cache],
        ..section(health, headline)
    }
}
