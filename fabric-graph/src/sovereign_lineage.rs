//! Sans-I/O `O(E log V)` sovereign causal lineage join across Nomos, Acumen, Imprint, and HexCore.

pub use crate::sovereign_types::{
    AcumenStage, HexCoreStage, ImprintStage, NomosStage, SovereignCausalEdge,
    SovereignLineageChain, SovereignLineageReport, SovereignObservation,
};
use crate::{CausalGraph, EdgeKind, NodeKind};
use fabric_core::HostSnapshot;
use std::collections::BTreeMap;

/// Parses a JSON object string into a sorted `BTreeMap<String, String>` in `O(K log K)` time.
#[must_use]
pub fn parse_json_attributes(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return out;
    }
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
    else {
        return out;
    };
    for (k, v) in map {
        match v {
            serde_json::Value::String(s) => {
                out.insert(k, s);
            }
            serde_json::Value::Number(n) => {
                out.insert(k, n.to_string());
            }
            serde_json::Value::Bool(b) => {
                out.insert(k, b.to_string());
            }
            _ => {}
        }
    }
    out
}

/// Joins `E` observations across `V` correlation IDs in `O(E log V)` time and `O(E)` space.
#[must_use]
pub fn build_sovereign_lineage(
    observations: &[SovereignObservation],
    host_snapshot: Option<&HostSnapshot>,
) -> SovereignLineageReport {
    let mut grouped: BTreeMap<&str, Vec<&SovereignObservation>> = BTreeMap::new();
    let mut unlinked = 0usize;

    for obs in observations {
        let corr = if !obs.correlation_id.is_empty() {
            Some(obs.correlation_id.as_str())
        } else {
            obs.attributes
                .get("correlation_id")
                .or_else(|| obs.attributes.get("context_run_id"))
                .or_else(|| obs.attributes.get("trace_id"))
                .map(String::as_str)
                .filter(|s| !s.is_empty())
        };
        if let Some(cid) = corr {
            grouped.entry(cid).or_default().push(obs);
        } else {
            unlinked += 1;
        }
    }

    let mut chains = Vec::with_capacity(grouped.len());
    for (cid, mut obs_list) in grouped {
        obs_list.sort_by(|a, b| {
            (
                a.timestamp_ms,
                a.domain.as_str(),
                a.unit.as_deref().unwrap_or(""),
            )
                .cmp(&(
                    b.timestamp_ms,
                    b.domain.as_str(),
                    b.unit.as_deref().unwrap_or(""),
                ))
        });
        let mut chain = SovereignLineageChain {
            correlation_id: cid.to_owned(),
            first_timestamp_ms: i64::MAX,
            last_timestamp_ms: i64::MIN,
            observation_count: obs_list.len(),
            ..Default::default()
        };
        if let Some(snap) = host_snapshot {
            chain.nomos.host = Some(snap.hostname.clone());
            chain.nomos.psi_memory_some_avg10 = Some(snap.psi.memory_some.avg10);
        }
        for obs in obs_list {
            chain.first_timestamp_ms = chain.first_timestamp_ms.min(obs.timestamp_ms);
            chain.last_timestamp_ms = chain.last_timestamp_ms.max(obs.timestamp_ms);
            ingest_observation_into_chain(obs, &mut chain);
        }
        if chain.first_timestamp_ms == i64::MAX {
            chain.first_timestamp_ms = 0;
            chain.last_timestamp_ms = 0;
        }
        build_stage_edges(&mut chain);
        chains.push(chain);
    }

    SovereignLineageReport {
        total_observations: observations.len(),
        joined_correlations: chains.len(),
        unlinked_observations: unlinked,
        chains,
    }
}

/// Attaches joined sovereign lineage stages and edges into `CausalGraph` in `O(V)` time.
pub fn attach_sovereign_lineage_to_graph(report: &SovereignLineageReport, graph: &mut CausalGraph) {
    type StageRow<'a> = (&'a str, usize, NodeKind, Option<(&'a str, &'a str)>);
    for chain in &report.chains {
        let cid = &chain.correlation_id;
        let stages: [StageRow<'_>; 4] = [
            (
                "nomos",
                chain.nomos.observation_count,
                NodeKind::SystemdUnit,
                chain.nomos.host.as_deref().map(|v| ("host", v)),
            ),
            (
                "acumen",
                chain.acumen.observation_count,
                NodeKind::Agent,
                chain
                    .acumen
                    .lora_sha256
                    .as_deref()
                    .map(|v| ("acumen.lora_sha256", v)),
            ),
            (
                "imprint",
                chain.imprint.observation_count,
                NodeKind::Session,
                chain
                    .imprint
                    .canary_verdict
                    .as_deref()
                    .map(|v| ("imprint.canary_verdict", v)),
            ),
            (
                "hexcore",
                chain.hexcore.observation_count,
                NodeKind::Agent,
                chain
                    .hexcore
                    .warrant_status
                    .as_deref()
                    .map(|v| ("hexcore.warrant_status", v)),
            ),
        ];
        for (stage, count, kind, extra) in stages {
            if count == 0 {
                continue;
            }
            let mut meta = BTreeMap::from([("correlation_id".into(), cid.clone())]);
            if let Some((key, val)) = extra {
                meta.insert(key.into(), val.to_owned());
            }
            graph.upsert_node(
                format!("sovereign:{stage}:{cid}"),
                kind,
                format!("{stage}:{cid}"),
                meta,
            );
        }
        for edge in &chain.edges {
            let kind = match edge.from_stage.as_str() {
                "nomos" => EdgeKind::Controls,
                "acumen" => EdgeKind::Spawns,
                _ => EdgeKind::RunsIn,
            };
            graph.add_edge(
                format!("sovereign:{}:{cid}", edge.from_stage),
                format!("sovereign:{}:{cid}", edge.to_stage),
                kind,
                1.0,
                &edge.relation,
            );
        }
    }
}

fn ingest_observation_into_chain(obs: &SovereignObservation, chain: &mut SovereignLineageChain) {
    let a = &obs.attributes;
    if obs.host.is_some()
        || obs.slice.is_some()
        || obs.unit.is_some()
        || a.contains_key("accelerator.device")
        || a.contains_key("accelerator.clock_mhz")
        || a.contains_key("verification.gate")
        || a.contains_key("verification.status")
        || a.contains_key("nomos.gate")
        || a.contains_key("nomos.slice")
        || a.contains_key("silicon.phase")
        || a.keys().any(|k| {
            k.starts_with("energy.")
                || k.starts_with("hardware.")
                || k.starts_with("foundry.")
                || k.starts_with("fleet.")
        })
    {
        chain.nomos.observation_count += 1;
        if let Some(h) = &obs.host {
            chain.nomos.host = Some(h.clone());
        }
        if let Some(u) = &obs.unit {
            chain.nomos.unit = Some(u.clone());
        }
        if let Some(s) = obs
            .slice
            .as_ref()
            .or_else(|| a.get("nomos.slice"))
            .or_else(|| a.get("slice"))
        {
            chain.nomos.slice = Some(s.clone());
        }
        attr_str(a, "accelerator.device", &mut chain.nomos.accelerator_device);
        if let Some(g) = a.get("verification.gate").or_else(|| a.get("nomos.gate")) {
            chain.nomos.verification_gate = Some(g.clone());
        }
        attr_str(
            a,
            "verification.status",
            &mut chain.nomos.verification_status,
        );
        attr_f64(
            a,
            "accelerator.clock_mhz",
            &mut chain.nomos.accelerator_clock_mhz,
        );
        attr_str(a, "silicon.phase", &mut chain.nomos.silicon_phase);
        attr_energy_joules(
            a,
            "energy.joules_per_token",
            "energy.joules_per_token_uj",
            &mut chain.nomos.energy_joules_per_token,
        );
        attr_energy_joules(
            a,
            "energy.joules_per_warrant",
            "energy.joules_per_warrant_uj",
            &mut chain.nomos.energy_joules_per_warrant,
        );
        attr_str(a, "hardware.component", &mut chain.nomos.hardware_component);
        attr_str(a, "hardware.symptom", &mut chain.nomos.hardware_symptom);
        attr_str(
            a,
            "hardware.smid_or_core",
            &mut chain.nomos.hardware_smid_or_core,
        );
        attr_str(
            a,
            "hardware.accommodation",
            &mut chain.nomos.hardware_accommodation,
        );
        attr_num(
            a,
            "hardware.quarantined_pages",
            &mut chain.nomos.hardware_quarantined_pages,
        );
        attr_f64(
            a,
            "foundry.achieved_tflops",
            &mut chain.nomos.foundry_achieved_tflops,
        );
        attr_f64(
            a,
            "foundry.hbm_bw_gbps",
            &mut chain.nomos.foundry_hbm_bw_gbps,
        );
        attr_num(
            a,
            "foundry.vram_active_bytes",
            &mut chain.nomos.foundry_vram_active_bytes,
        );
        attr_num(a, "fleet.active_slots", &mut chain.nomos.fleet_active_slots);
        attr_f64(a, "fleet.cu_burned", &mut chain.nomos.fleet_cu_burned);
        attr_energy_joules(
            a,
            "energy.joules_per_verified_task",
            "energy.joules_per_verified_task_uj",
            &mut chain.nomos.energy_joules_per_verified_task,
        );
    }

    if a.keys()
        .any(|k| k.starts_with("acumen.") || k.starts_with("mesh.") || k.starts_with("engram."))
        || a.contains_key("execution.duration_ms")
    {
        chain.acumen.observation_count += 1;
        attr_num(a, "acumen.t0_hits", &mut chain.acumen.t0_hits);
        attr_num(a, "acumen.t1_hits", &mut chain.acumen.t1_hits);
        attr_num(a, "acumen.t2_hits", &mut chain.acumen.t2_hits);
        attr_num(
            a,
            "acumen.top32_entropy_unats",
            &mut chain.acumen.top32_entropy_unats,
        );
        attr_num(
            a,
            "acumen.router_dispersion_ppm",
            &mut chain.acumen.router_dispersion_ppm,
        );
        attr_num(a, "acumen.vsa_cycle_q16", &mut chain.acumen.vsa_cycle_q16);
        attr_str(a, "acumen.lora_sha256", &mut chain.acumen.lora_sha256);
        attr_str(a, "acumen.d8_hash", &mut chain.acumen.d8_hash);
        attr_f64(
            a,
            "execution.duration_ms",
            &mut chain.acumen.step_latency_ms,
        );
        attr_num(
            a,
            "acumen.l2_persist_bytes",
            &mut chain.acumen.l2_persist_bytes,
        );
        attr_num(
            a,
            "acumen.elastic_t0_fastpath_ratio_ppm",
            &mut chain.acumen.elastic_t0_fastpath_ratio_ppm,
        );
        attr_f64(
            a,
            "acumen.spec_accept_len",
            &mut chain.acumen.spec_accept_len,
        );
        attr_num(
            a,
            "acumen.quest_kv_ratio_ppm",
            &mut chain.acumen.quest_kv_ratio_ppm,
        );
        attr_f64(a, "mesh.rtt_us", &mut chain.acumen.mesh_rtt_us);
        attr_str(
            a,
            "mesh.toploc_verdict",
            &mut chain.acumen.mesh_toploc_verdict,
        );
        attr_num(
            a,
            "mesh.fallback_t2_count",
            &mut chain.acumen.mesh_fallback_t2_count,
        );
        attr_f64(
            a,
            "engram.overlap_hidden_pct",
            &mut chain.acumen.engram_overlap_hidden_pct,
        );
        attr_f64(
            a,
            "engram.nvme_prefetch_us",
            &mut chain.acumen.engram_nvme_prefetch_us,
        );
        attr_num(
            a,
            "engram.page_cache_delta_bytes",
            &mut chain.acumen.engram_page_cache_delta_bytes,
        );
    }

    if a.keys().any(|k| k.starts_with("imprint.")) {
        chain.imprint.observation_count += 1;
        attr_num(
            a,
            "imprint.delta_nll_ub_unats",
            &mut chain.imprint.delta_nll_ub_unats,
        );
        attr_str(
            a,
            "imprint.canary_verdict",
            &mut chain.imprint.canary_verdict,
        );
        if let Some(s) = a
            .get("imprint.lora_sha256")
            .or_else(|| a.get("acumen.lora_sha256"))
        {
            chain.imprint.lora_sha256 = Some(s.clone());
        }
    }

    if a.keys().any(|k| k.starts_with("hexcore."))
        || a.contains_key("tokens.total")
        || a.contains_key("execution.status")
    {
        chain.hexcore.observation_count += 1;
        attr_str(
            a,
            "hexcore.warrant_status",
            &mut chain.hexcore.warrant_status,
        );
        attr_str(a, "hexcore.voc_action", &mut chain.hexcore.voc_action);
        attr_num(a, "tokens.total", &mut chain.hexcore.turn_tokens);
        attr_str(a, "execution.status", &mut chain.hexcore.execution_status);
    }
}

fn build_stage_edges(chain: &mut SovereignLineageChain) {
    let stages = [
        ("nomos", "hosts_and_verifies", chain.nomos.observation_count),
        ("acumen", "executes_step", chain.acumen.observation_count),
        (
            "imprint",
            "consolidates_lora",
            chain.imprint.observation_count,
        ),
        (
            "hexcore",
            "evaluates_warrant",
            chain.hexcore.observation_count,
        ),
    ];
    let present: Vec<_> = stages.into_iter().filter(|s| s.2 > 0).collect();
    for pair in present.windows(2) {
        chain.edges.push(SovereignCausalEdge {
            from_stage: pair[0].0.to_owned(),
            to_stage: pair[1].0.to_owned(),
            correlation_id: chain.correlation_id.clone(),
            relation: pair[1].1.to_owned(),
        });
    }
}

fn attr_str(a: &BTreeMap<String, String>, k: &str, dst: &mut Option<String>) {
    if let Some(v) = a.get(k) {
        *dst = Some(v.clone());
    }
}
fn attr_f64(a: &BTreeMap<String, String>, k: &str, dst: &mut Option<f64>) {
    if let Some(v) = a
        .get(k)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
    {
        *dst = Some(v);
    }
}
fn attr_energy_joules(
    a: &BTreeMap<String, String>,
    joules_key: &str,
    uj_key: &str,
    dst: &mut Option<f64>,
) {
    if let Some(v) = a
        .get(joules_key)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
    {
        *dst = Some(v);
    } else if let Some(uj) = a
        .get(uj_key)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
    {
        *dst = Some(uj * 1e-6);
    }
}
fn attr_num<T: std::str::FromStr>(a: &BTreeMap<String, String>, k: &str, dst: &mut Option<T>) {
    if let Some(v) = a.get(k).and_then(|s| s.parse::<T>().ok()) {
        *dst = Some(v);
    }
}
