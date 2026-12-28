//! Row 4: warrants, the mesh and rented accelerators.

use super::format::{decimal, grouped, micros, net_rate};
use super::project::Findings;
use super::sample::{BindObservation, FlightDeckSample, LinkKind, LinkSample};
use super::view::{DetailGroup, Field, Health, PowerState, Section, Tone};
use crate::conventions::{
    FLEET_ACTIVE_SLOTS, FLEET_CU_BURNED, FOUNDRY_ACHIEVED_TFLOPS, FOUNDRY_HBM_BW_GBPS,
    HEXCORE_VOC_ACTION, HEXCORE_WARRANT_STATUS, IMPRINT_CANARY_VERDICT, IMPRINT_DELTA_NLL_UB_UNATS,
    MESH_FALLBACK_T2_COUNT, MESH_RTT_US, MESH_TOPLOC_VERDICT,
};

/// Words a verdict uses when it needs attention.
const BAD_VERDICTS: [&str; 7] = [
    "rejected", "revoked", "failed", "expired", "mismatch", "refuted", "invalid",
];

fn verdict(
    sample: &FlightDeckSample,
    label: &str,
    name: &str,
    key: &str,
    findings: &mut Findings,
) -> Field {
    let Some(text) = sample.signals.text(key, sample.now_unix_ms) else {
        return Field::new(label, None);
    };
    let lower = text.to_ascii_lowercase();
    if BAD_VERDICTS.iter().any(|bad| lower.contains(bad)) {
        findings.add(
            Health::Warn,
            format!("{name} says {}.", crate::sanitize_terminal_text(&lower)),
        );
        return Field::toned(label, text, Tone::Warn);
    }
    Field::toned(label, text, Tone::Good)
}

fn link_state(link: &LinkSample) -> String {
    match (link.up, link.speed_mbps) {
        (false, _) => "down".into(),
        (true, Some(speed)) => format!("{} Mb/s", grouped(u64::from(speed))),
        (true, None) => "up".into(),
    }
}

pub(super) fn project(sample: &FlightDeckSample, state: PowerState) -> Section {
    let now = sample.now_unix_ms;
    let signals = &sample.signals;
    let network = &sample.network;
    let mut findings = Findings::new();

    let warrant = verdict(
        sample,
        "warrant",
        "HexCore's warrant",
        HEXCORE_WARRANT_STATUS,
        &mut findings,
    );
    let canary = verdict(
        sample,
        "canary",
        "Imprint's canary",
        IMPRINT_CANARY_VERDICT,
        &mut findings,
    );
    let toploc = verdict(
        sample,
        "toploc",
        "The TOPLOC check",
        MESH_TOPLOC_VERDICT,
        &mut findings,
    );
    if network.bind == BindObservation::Exposed {
        findings.add(
            Health::Crit,
            "The inference port is open beyond loopback and the mesh.",
        );
    }
    // Prefer the link that is up when there is more than one port.
    let pick = |kind: LinkKind| {
        network
            .links
            .iter()
            .filter(|link| link.kind == kind)
            .max_by_key(|link| link.up)
    };
    let wired = pick(LinkKind::Wired);
    let mesh = pick(LinkKind::Mesh);
    if wired.is_some_and(|link| !link.up) {
        findings.add(Health::Warn, "The wired link is down.");
    }

    let slots = signals.count(FLEET_ACTIVE_SLOTS, now).unwrap_or(0);
    let unreaped = signals.count("suspect_unreaped_count", now);
    if let Some(count) = unreaped.filter(|count| *count > 0) {
        findings.add(
            Health::Crit,
            format!("{count} rented machine(s) may still be running and billing."),
        );
    }
    let calm = if network.links.is_empty() {
        (Health::NoData, "No network link could be read.".into())
    } else if slots > 0 {
        (Health::Ok, format!("{slots} rented slot(s) active."))
    } else {
        (
            Health::Ok,
            "Links are up. No cloud lease is reported.".into(),
        )
    };
    let (health, headline, notes) = findings.conclude(calm);

    let bind = match network.bind {
        BindObservation::Unread => Field::new("serves on", None),
        BindObservation::NotListening => Field::toned("serves on", "nothing".into(), Tone::Muted),
        BindObservation::Loopback => Field::new("serves on", Some("loopback".into())),
        BindObservation::AuthenticatedMesh => Field::new("serves on", Some("mesh".into())),
        BindObservation::Exposed => Field::toned("serves on", "open net".into(), Tone::Bad),
    };
    let tunnel = Field::new(
        "blade link",
        network
            .tunnel_up
            .map(|up| if up { "up" } else { "down" }.to_owned()),
    );
    let rate = |link: Option<&LinkSample>, pick: fn(&LinkSample) -> Option<u64>| {
        link.and_then(pick).map(net_rate)
    };
    let mut fields = vec![
        Field::new("wired", wired.map(link_state)),
        Field::new("receive", rate(wired, |link| link.rx_bytes_per_s)),
        Field::new("send", rate(wired, |link| link.tx_bytes_per_s)),
        Field::new("mesh", mesh.map(link_state)),
        bind,
        Field::new("mesh rtt", signals.count(MESH_RTT_US, now).map(micros)),
        tunnel,
        Field::new("cloud", Some(format!("{slots} active"))),
    ];
    let custody = vec![
        warrant,
        Field::new("action", signals.text(HEXCORE_VOC_ACTION, now)),
        canary,
        Field::new(
            "nll bound",
            signals
                .number(IMPRINT_DELTA_NLL_UB_UNATS, now)
                .map(|unats| format!("{} unats", decimal(unats, 0))),
        ),
        toploc,
        Field::new(
            "t2 fallback",
            signals.count(MESH_FALLBACK_T2_COUNT, now).map(grouped),
        ),
    ];
    // Warrants lead while serving. Parked, an absent one isn't worth the space.
    if state == PowerState::Serving {
        fields.splice(0..0, custody);
    } else {
        fields.extend(custody.into_iter().filter(|field| field.value != "—"));
    }

    let mut detail: Vec<DetailGroup> = network
        .links
        .iter()
        .map(|link| DetailGroup {
            title: crate::sanitize_terminal_text(&format!("Link {}", link.name)),
            fields: vec![
                Field::new("state", Some(link_state(link))),
                Field::new("receive", rate(Some(link), |link| link.rx_bytes_per_s)),
                Field::new("send", rate(Some(link), |link| link.tx_bytes_per_s)),
            ],
        })
        .collect();
    if slots > 0 {
        let money = |key: &str| signals.number(key, now).map(|usd| format!("${usd:.2}"));
        detail.push(DetailGroup {
            title: "Rented accelerators ($1.33 a day, $40 a month at most)".into(),
            fields: vec![
                Field::new("slots", Some(slots.to_string())),
                Field::new(
                    "units",
                    signals
                        .number(FLEET_CU_BURNED, now)
                        .map(|cu| decimal(cu, 1)),
                ),
                Field::new(
                    "tflops",
                    signals
                        .number(FOUNDRY_ACHIEVED_TFLOPS, now)
                        .map(|n| decimal(n, 1)),
                ),
                Field::new(
                    "hbm",
                    signals
                        .number(FOUNDRY_HBM_BW_GBPS, now)
                        .map(|n| format!("{n:.0} GB/s")),
                ),
                Field::new("today", money("spot_spend_day_usd")),
                Field::new("this month", money("spot_spend_month_usd")),
                Field::new("unreaped", unreaped.map(grouped)),
            ],
        });
    }
    Section {
        title: "Custody",
        health,
        headline,
        notes,
        gauge: None,
        fields,
        trends: Vec::new(),
        detail,
    }
}
