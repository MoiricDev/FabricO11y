//! Zero-float monotonic promotion ratchet, UI responsiveness, and digest evaluator.

use super::pareto::rank_escalation_postures;
use super::{
    EscalationParetoReport, MAX_EVAL_NLL_REGRESSION_MICRO_NATS, MAX_SSE_P95_OVER_P50_BPS,
    MAX_UI_FRAME_P99_US, MIN_SERVING_VRAM_FREE_MIB, MIN_SSE_P95_OVER_P50_BPS, MetricRatchetDelta,
    MetricRatchetTier, MoiricRatchetError, MoiricRatchetReport, MoiricRatchetRequest,
    RATCHET_DEADBAND_BPS, RatchetSnapshot, RatchetVerdict,
};
use fabric_evidence::sha256_bytes;

const BPS_DENOM: u128 = 10_000;

fn hex_encode_32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn validate_snapshot(label: &str, snap: &RatchetSnapshot) -> Result<(), MoiricRatchetError> {
    if snap.ns_per_tok == 0 {
        return Err(MoiricRatchetError::domain(
            "non_positive_metric",
            format!("{label}.ns_per_tok must be > 0"),
        ));
    }
    if snap.dual_rail_uj_per_task == 0 {
        return Err(MoiricRatchetError::domain(
            "non_positive_metric",
            format!("{label}.dual_rail_uj_per_task must be > 0"),
        ));
    }
    if snap.ui_frame_p99_us == 0 {
        return Err(MoiricRatchetError::domain(
            "non_positive_metric",
            format!("{label}.ui_frame_p99_us must be > 0"),
        ));
    }
    if snap.sse_p95_over_p50_bps < MIN_SSE_P95_OVER_P50_BPS {
        return Err(MoiricRatchetError::domain(
            "sse_ratio_below_unity",
            format!(
                "{label}.sse_p95_over_p50_bps ({}) must be >= {}",
                snap.sse_p95_over_p50_bps, MIN_SSE_P95_OVER_P50_BPS
            ),
        ));
    }
    Ok(())
}

fn evaluate_lower_is_better_metric(
    incumbent: u64,
    candidate: u64,
) -> Result<MetricRatchetDelta, MoiricRatchetError> {
    let inc = u128::from(incumbent);
    let cand = u128::from(candidate);
    let deadband = u128::from(RATCHET_DEADBAND_BPS);
    let lhs = cand
        .checked_mul(BPS_DENOM)
        .ok_or_else(|| MoiricRatchetError::overflow("candidate * 10_000 overflow"))?;
    let improve_bound = inc
        .checked_mul(BPS_DENOM - deadband)
        .ok_or_else(|| MoiricRatchetError::overflow("incumbent * 9_950 overflow"))?;
    let regress_bound = inc
        .checked_mul(BPS_DENOM + deadband)
        .ok_or_else(|| MoiricRatchetError::overflow("incumbent * 10_050 overflow"))?;

    let tier = if lhs <= improve_bound {
        MetricRatchetTier::Improved
    } else if lhs > regress_bound {
        MetricRatchetTier::Regressed
    } else {
        MetricRatchetTier::DeadbandNeutral
    };

    let diff = i128::from(incumbent) - i128::from(candidate);
    let scaled = diff
        .checked_mul(BPS_DENOM as i128)
        .ok_or_else(|| MoiricRatchetError::overflow("improvement_bps numerator overflow"))?;
    let improvement_bps = i64::try_from(scaled / i128::from(incumbent))
        .map_err(|_| MoiricRatchetError::overflow("improvement_bps overflows i64"))?;

    Ok(MetricRatchetDelta {
        incumbent,
        candidate,
        improvement_bps,
        tier,
    })
}

fn push_delta(buf: &mut Vec<u8>, d: &MetricRatchetDelta) {
    buf.extend_from_slice(&d.incumbent.to_le_bytes());
    buf.extend_from_slice(&d.candidate.to_le_bytes());
    buf.extend_from_slice(&d.improvement_bps.to_le_bytes());
    buf.push(d.tier.digest_tag());
}

#[allow(clippy::too_many_arguments)]
fn hash_report(
    verdict: RatchetVerdict,
    ns_per_tok: &MetricRatchetDelta,
    dual_rail_uj_per_task: &MetricRatchetDelta,
    ui_frame_p99_us: &MetricRatchetDelta,
    sse_p95_over_p50_bps: &MetricRatchetDelta,
    eval_nll_delta_micro_nats: i64,
    vram_free_serving_mib: u64,
    vram_idle_parked_mib: u64,
    ui_responsive: bool,
    rejection_reasons: &[String],
    pareto: &EscalationParetoReport,
) -> String {
    let mut buf = Vec::with_capacity(256);
    buf.extend_from_slice(b"FABRIC_MOIRIC_RATCHET_V1\0");
    buf.push(verdict.digest_tag());
    buf.extend_from_slice(&RATCHET_DEADBAND_BPS.to_le_bytes());
    buf.push(1u8);
    push_delta(&mut buf, ns_per_tok);
    push_delta(&mut buf, dual_rail_uj_per_task);
    push_delta(&mut buf, ui_frame_p99_us);
    push_delta(&mut buf, sse_p95_over_p50_bps);
    buf.extend_from_slice(&eval_nll_delta_micro_nats.to_le_bytes());
    buf.extend_from_slice(&vram_free_serving_mib.to_le_bytes());
    buf.extend_from_slice(&vram_idle_parked_mib.to_le_bytes());
    buf.push(u8::from(ui_responsive));
    buf.extend_from_slice(&(rejection_reasons.len() as u32).to_le_bytes());
    for reason in rejection_reasons {
        buf.extend_from_slice(&(reason.len() as u32).to_le_bytes());
        buf.extend_from_slice(reason.as_bytes());
    }
    buf.push(pareto.winning_posture.digest_tag());
    buf.extend_from_slice(&(pareto.ranked_postures.len() as u32).to_le_bytes());
    for r in &pareto.ranked_postures {
        buf.push(r.posture.digest_tag());
        buf.extend_from_slice(&r.pareto_rank.to_le_bytes());
        buf.push(u8::from(r.pareto_optimal));
        buf.extend_from_slice(&r.verified_pass_bps.to_le_bytes());
        buf.extend_from_slice(&r.mean_dual_rail_uj.to_le_bytes());
        buf.extend_from_slice(&r.mean_cloud_nusd.to_le_bytes());
        buf.extend_from_slice(&r.mean_wall_us.to_le_bytes());
        buf.extend_from_slice(&r.false_escalation_bps.to_le_bytes());
    }
    hex_encode_32(&sha256_bytes(&buf))
}

/// Evaluates candidate vs. incumbent promotion under the two-tier `50 bps` deadband,
/// enforces UI responsiveness and VRAM/NLL/power guardrails, and ranks empirical
/// `MoE E_ext` escalation postures by non-dominated Pareto front.
///
/// Complexity: `O(P^2)` time and `O(P)` auxiliary space for `P <= 64` postures.
pub fn evaluate_moiric_ratchet(
    req: &MoiricRatchetRequest,
) -> Result<MoiricRatchetReport, MoiricRatchetError> {
    if !req.unpinned_power_verified {
        return Err(MoiricRatchetError::domain(
            "unpinned_power_unverified",
            "unpinned_power_verified must be true for Moiric promotion ratchet evaluation",
        ));
    }
    validate_snapshot("incumbent", &req.incumbent)?;
    validate_snapshot("candidate", &req.candidate)?;

    let ns_per_tok =
        evaluate_lower_is_better_metric(req.incumbent.ns_per_tok, req.candidate.ns_per_tok)?;
    let dual_rail_uj_per_task = evaluate_lower_is_better_metric(
        req.incumbent.dual_rail_uj_per_task,
        req.candidate.dual_rail_uj_per_task,
    )?;
    let ui_frame_p99_us = evaluate_lower_is_better_metric(
        req.incumbent.ui_frame_p99_us,
        req.candidate.ui_frame_p99_us,
    )?;
    let sse_p95_over_p50_bps = evaluate_lower_is_better_metric(
        u64::from(req.incumbent.sse_p95_over_p50_bps),
        u64::from(req.candidate.sse_p95_over_p50_bps),
    )?;

    let nll_delta_i128 = i128::from(req.candidate.eval_nll_micro_nats)
        - i128::from(req.incumbent.eval_nll_micro_nats);
    let eval_nll_delta_micro_nats = i64::try_from(nll_delta_i128)
        .map_err(|_| MoiricRatchetError::overflow("eval_nll_delta_micro_nats overflows i64"))?;

    let mut rejection_reasons = Vec::new();
    if eval_nll_delta_micro_nats > MAX_EVAL_NLL_REGRESSION_MICRO_NATS as i64 {
        rejection_reasons.push(format!(
            "eval_nll_delta_micro_nats ({eval_nll_delta_micro_nats}) exceeds +{MAX_EVAL_NLL_REGRESSION_MICRO_NATS}"
        ));
    }
    if req.candidate.vram_free_serving_mib < MIN_SERVING_VRAM_FREE_MIB {
        rejection_reasons.push(format!(
            "vram_free_serving_mib ({}) below {} MiB floor",
            req.candidate.vram_free_serving_mib, MIN_SERVING_VRAM_FREE_MIB
        ));
    }
    if req.candidate.vram_idle_parked_mib != 0 {
        rejection_reasons.push(format!(
            "vram_idle_parked_mib ({}) must equal 0 MiB",
            req.candidate.vram_idle_parked_mib
        ));
    }
    let ui_p99_ok = req.candidate.ui_frame_p99_us <= MAX_UI_FRAME_P99_US
        && ui_frame_p99_us.tier != MetricRatchetTier::Regressed;
    if req.candidate.ui_frame_p99_us > MAX_UI_FRAME_P99_US {
        rejection_reasons.push(format!(
            "ui_frame_p99_us ({}) exceeds {} us 60 FPS ceiling",
            req.candidate.ui_frame_p99_us, MAX_UI_FRAME_P99_US
        ));
    } else if ui_frame_p99_us.tier == MetricRatchetTier::Regressed {
        rejection_reasons.push(format!(
            "ui_frame_p99_us regressed past {RATCHET_DEADBAND_BPS} bps deadband"
        ));
    }
    let sse_ok = req.candidate.sse_p95_over_p50_bps <= MAX_SSE_P95_OVER_P50_BPS
        && sse_p95_over_p50_bps.tier != MetricRatchetTier::Regressed;
    if req.candidate.sse_p95_over_p50_bps > MAX_SSE_P95_OVER_P50_BPS {
        rejection_reasons.push(format!(
            "sse_p95_over_p50_bps ({}) exceeds {} bps ceiling",
            req.candidate.sse_p95_over_p50_bps, MAX_SSE_P95_OVER_P50_BPS
        ));
    } else if sse_p95_over_p50_bps.tier == MetricRatchetTier::Regressed {
        rejection_reasons.push(format!(
            "sse_p95_over_p50_bps regressed past {RATCHET_DEADBAND_BPS} bps deadband"
        ));
    }
    if ns_per_tok.tier == MetricRatchetTier::Regressed {
        rejection_reasons.push(format!(
            "ns_per_tok regressed past {RATCHET_DEADBAND_BPS} bps deadband"
        ));
    }
    if dual_rail_uj_per_task.tier == MetricRatchetTier::Regressed {
        rejection_reasons.push(format!(
            "dual_rail_uj_per_task regressed past {RATCHET_DEADBAND_BPS} bps deadband"
        ));
    }

    let ui_responsive = ui_p99_ok && sse_ok;
    let verdict = if !rejection_reasons.is_empty() {
        RatchetVerdict::Reject
    } else if ns_per_tok.tier == MetricRatchetTier::Improved
        || dual_rail_uj_per_task.tier == MetricRatchetTier::Improved
    {
        RatchetVerdict::Promote
    } else {
        RatchetVerdict::HoldIncumbent
    };

    let escalation_pareto = rank_escalation_postures(&req.postures)?;
    let report_sha256 = hash_report(
        verdict,
        &ns_per_tok,
        &dual_rail_uj_per_task,
        &ui_frame_p99_us,
        &sse_p95_over_p50_bps,
        eval_nll_delta_micro_nats,
        req.candidate.vram_free_serving_mib,
        req.candidate.vram_idle_parked_mib,
        ui_responsive,
        &rejection_reasons,
        &escalation_pareto,
    );

    Ok(MoiricRatchetReport {
        verdict,
        deadband_bps: RATCHET_DEADBAND_BPS,
        unpinned_power_verified: true,
        ns_per_tok,
        dual_rail_uj_per_task,
        ui_frame_p99_us,
        sse_p95_over_p50_bps,
        eval_nll_delta_micro_nats,
        vram_free_serving_mib: req.candidate.vram_free_serving_mib,
        vram_idle_parked_mib: req.candidate.vram_idle_parked_mib,
        ui_responsive,
        rejection_reasons,
        escalation_pareto,
        report_sha256,
    })
}
