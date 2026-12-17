//! Deterministic non-dominated Pareto ranking for empirical `MoE E_ext` escalation postures.

use super::{
    EscalationParetoReport, EscalationPostureKind, EscalationPostureRank, EscalationPostureSample,
    MAX_ESCALATION_POSTURES, MoiricRatchetError,
};
use std::cmp::Reverse;
use std::collections::BTreeMap;

const MAX_BPS: u32 = 10_000;

fn dominates(a: &EscalationPostureSample, b: &EscalationPostureSample) -> bool {
    let all_ge_better = a.verified_pass_bps >= b.verified_pass_bps
        && a.mean_dual_rail_uj <= b.mean_dual_rail_uj
        && a.mean_cloud_nusd <= b.mean_cloud_nusd
        && a.mean_wall_us <= b.mean_wall_us
        && a.false_escalation_bps <= b.false_escalation_bps;
    let strictly_better = a.verified_pass_bps > b.verified_pass_bps
        || a.mean_dual_rail_uj < b.mean_dual_rail_uj
        || a.mean_cloud_nusd < b.mean_cloud_nusd
        || a.mean_wall_us < b.mean_wall_us
        || a.false_escalation_bps < b.false_escalation_bps;
    all_ge_better && strictly_better
}

pub(crate) fn rank_escalation_postures(
    samples: &[EscalationPostureSample],
) -> Result<EscalationParetoReport, MoiricRatchetError> {
    if samples.is_empty() {
        return Err(MoiricRatchetError::domain(
            "empty_postures",
            "postures must contain at least one measured escalation posture",
        ));
    }
    if samples.len() > MAX_ESCALATION_POSTURES {
        return Err(MoiricRatchetError::domain(
            "too_many_postures",
            format!("postures exceeds maximum of {MAX_ESCALATION_POSTURES}"),
        ));
    }

    let mut canonical: BTreeMap<EscalationPostureKind, EscalationPostureSample> = BTreeMap::new();
    for &sample in samples {
        if sample.verified_pass_bps > MAX_BPS {
            return Err(MoiricRatchetError::domain(
                "bps_out_of_range",
                format!(
                    "{}.verified_pass_bps ({}) exceeds {}",
                    sample.posture.as_str(),
                    sample.verified_pass_bps,
                    MAX_BPS
                ),
            ));
        }
        if sample.false_escalation_bps > MAX_BPS {
            return Err(MoiricRatchetError::domain(
                "bps_out_of_range",
                format!(
                    "{}.false_escalation_bps ({}) exceeds {}",
                    sample.posture.as_str(),
                    sample.false_escalation_bps,
                    MAX_BPS
                ),
            ));
        }
        if sample.mean_dual_rail_uj == 0 || sample.mean_wall_us == 0 {
            return Err(MoiricRatchetError::domain(
                "non_positive_metric",
                format!(
                    "{} requires mean_dual_rail_uj > 0 and mean_wall_us > 0",
                    sample.posture.as_str()
                ),
            ));
        }
        if canonical.insert(sample.posture, sample).is_some() {
            return Err(MoiricRatchetError::domain(
                "duplicate_posture",
                format!("duplicate escalation posture `{}`", sample.posture.as_str()),
            ));
        }
    }

    let ordered: Vec<EscalationPostureSample> = canonical.values().copied().collect();
    let n = ordered.len();
    let mut dominated_by: Vec<Vec<EscalationPostureKind>> = vec![Vec::new(); n];
    let mut dom_list: Vec<Vec<EscalationPostureKind>> = vec![Vec::new(); n];
    for i in 0..n {
        for j in 0..n {
            if i != j && dominates(&ordered[i], &ordered[j]) {
                dom_list[i].push(ordered[j].posture);
                dominated_by[j].push(ordered[i].posture);
            }
        }
    }

    let mut ranks = vec![0u32; n];
    let mut remaining: Vec<usize> = (0..n).collect();
    let mut front = 1u32;
    while !remaining.is_empty() {
        let mut current_front = Vec::new();
        for &idx in &remaining {
            let is_dominated = remaining
                .iter()
                .any(|&other| other != idx && dominates(&ordered[other], &ordered[idx]));
            if !is_dominated {
                current_front.push(idx);
            }
        }
        for &idx in &current_front {
            ranks[idx] = front;
        }
        remaining.retain(|idx| !current_front.contains(idx));
        front += 1;
    }

    let mut ranked_postures: Vec<EscalationPostureRank> = (0..n)
        .map(|i| {
            let s = ordered[i];
            EscalationPostureRank {
                posture: s.posture,
                pareto_rank: ranks[i],
                pareto_optimal: ranks[i] == 1,
                dominated_by: dominated_by[i].clone(),
                dominates: dom_list[i].clone(),
                verified_pass_bps: s.verified_pass_bps,
                mean_dual_rail_uj: s.mean_dual_rail_uj,
                mean_cloud_nusd: s.mean_cloud_nusd,
                mean_wall_us: s.mean_wall_us,
                false_escalation_bps: s.false_escalation_bps,
            }
        })
        .collect();

    ranked_postures.sort_by_key(|r| {
        (
            r.pareto_rank,
            Reverse(r.verified_pass_bps),
            r.false_escalation_bps,
            r.mean_cloud_nusd,
            r.mean_dual_rail_uj,
            r.mean_wall_us,
            r.posture,
        )
    });

    let pareto_frontier = ranked_postures
        .iter()
        .filter(|r| r.pareto_optimal)
        .map(|r| r.posture)
        .collect();
    let winning_posture = ranked_postures[0].posture;

    Ok(EscalationParetoReport {
        winning_posture,
        pareto_frontier,
        ranked_postures,
    })
}
