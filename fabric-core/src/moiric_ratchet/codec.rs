//! Strict lossless JSON request decoder for [`MoiricRatchetRequest`].

use super::lexer::StrictJsonParser;
use super::{
    EscalationPostureKind, EscalationPostureSample, MAX_ESCALATION_POSTURES,
    MAX_MOIRIC_RATCHET_INPUT_BYTES, MoiricRatchetError, MoiricRatchetReport, MoiricRatchetRequest,
    RatchetSnapshot, evaluate_moiric_ratchet,
};
use std::str::FromStr;

fn req_field<T>(value: Option<T>, name: &str) -> Result<T, MoiricRatchetError> {
    value.ok_or_else(|| {
        MoiricRatchetError::invalid_json(
            "missing_field",
            format!("missing required field `{name}`"),
        )
    })
}

fn parse_snapshot(
    parser: &mut StrictJsonParser<'_>,
    context: &str,
) -> Result<RatchetSnapshot, MoiricRatchetError> {
    let mut ns_per_tok = None;
    let mut dual_rail_uj_per_task = None;
    let mut eval_nll_micro_nats = None;
    let mut vram_free_serving_mib = None;
    let mut vram_idle_parked_mib = None;
    let mut ui_frame_p99_us = None;
    let mut sse_p95_over_p50_bps = None;
    parser.parse_object(context, |p, key| {
        match key {
            "ns_per_tok" => ns_per_tok = Some(p.parse_u64("ns_per_tok")?),
            "dual_rail_uj_per_task" => {
                dual_rail_uj_per_task = Some(p.parse_u64("dual_rail_uj_per_task")?)
            }
            "eval_nll_micro_nats" => {
                eval_nll_micro_nats = Some(p.parse_u64("eval_nll_micro_nats")?)
            }
            "vram_free_serving_mib" => {
                vram_free_serving_mib = Some(p.parse_u64("vram_free_serving_mib")?)
            }
            "vram_idle_parked_mib" => {
                vram_idle_parked_mib = Some(p.parse_u64("vram_idle_parked_mib")?)
            }
            "ui_frame_p99_us" => ui_frame_p99_us = Some(p.parse_u64("ui_frame_p99_us")?),
            "sse_p95_over_p50_bps" => {
                sse_p95_over_p50_bps = Some(p.parse_u32("sse_p95_over_p50_bps")?)
            }
            other => {
                return Err(MoiricRatchetError::invalid_json(
                    "unknown_field",
                    format!("unknown field `{other}` in {context}"),
                ));
            }
        }
        Ok(())
    })?;
    Ok(RatchetSnapshot {
        ns_per_tok: req_field(ns_per_tok, "ns_per_tok")?,
        dual_rail_uj_per_task: req_field(dual_rail_uj_per_task, "dual_rail_uj_per_task")?,
        eval_nll_micro_nats: req_field(eval_nll_micro_nats, "eval_nll_micro_nats")?,
        vram_free_serving_mib: req_field(vram_free_serving_mib, "vram_free_serving_mib")?,
        vram_idle_parked_mib: req_field(vram_idle_parked_mib, "vram_idle_parked_mib")?,
        ui_frame_p99_us: req_field(ui_frame_p99_us, "ui_frame_p99_us")?,
        sse_p95_over_p50_bps: req_field(sse_p95_over_p50_bps, "sse_p95_over_p50_bps")?,
    })
}

fn parse_posture(
    parser: &mut StrictJsonParser<'_>,
) -> Result<EscalationPostureSample, MoiricRatchetError> {
    let mut posture = None;
    let mut verified_pass_bps = None;
    let mut mean_dual_rail_uj = None;
    let mut mean_cloud_nusd = None;
    let mut mean_wall_us = None;
    let mut false_escalation_bps = None;
    parser.parse_object("posture", |p, key| {
        match key {
            "posture" => {
                let s = p.parse_string("posture")?;
                let parsed = EscalationPostureKind::from_str(&s)
                    .map_err(|msg| MoiricRatchetError::invalid_json("invalid_posture", msg))?;
                posture = Some(parsed);
            }
            "verified_pass_bps" => verified_pass_bps = Some(p.parse_u32("verified_pass_bps")?),
            "mean_dual_rail_uj" => mean_dual_rail_uj = Some(p.parse_u64("mean_dual_rail_uj")?),
            "mean_cloud_nusd" => mean_cloud_nusd = Some(p.parse_u64("mean_cloud_nusd")?),
            "mean_wall_us" => mean_wall_us = Some(p.parse_u64("mean_wall_us")?),
            "false_escalation_bps" => {
                false_escalation_bps = Some(p.parse_u32("false_escalation_bps")?)
            }
            other => {
                return Err(MoiricRatchetError::invalid_json(
                    "unknown_field",
                    format!("unknown field `{other}` in posture"),
                ));
            }
        }
        Ok(())
    })?;
    Ok(EscalationPostureSample {
        posture: req_field(posture, "posture")?,
        verified_pass_bps: req_field(verified_pass_bps, "verified_pass_bps")?,
        mean_dual_rail_uj: req_field(mean_dual_rail_uj, "mean_dual_rail_uj")?,
        mean_cloud_nusd: req_field(mean_cloud_nusd, "mean_cloud_nusd")?,
        mean_wall_us: req_field(mean_wall_us, "mean_wall_us")?,
        false_escalation_bps: req_field(false_escalation_bps, "false_escalation_bps")?,
    })
}

fn parse_postures(
    parser: &mut StrictJsonParser<'_>,
) -> Result<Vec<EscalationPostureSample>, MoiricRatchetError> {
    if !parser.take(b'[') {
        return Err(MoiricRatchetError::invalid_json(
            "expected_array",
            "expected JSON array for postures",
        ));
    }
    let mut out = Vec::new();
    if parser.peek() == Some(b']') {
        parser.take(b']');
        return Ok(out);
    }
    loop {
        if out.len() >= MAX_ESCALATION_POSTURES {
            return Err(MoiricRatchetError::invalid_json(
                "too_many_postures",
                format!("postures array exceeds {MAX_ESCALATION_POSTURES} entries"),
            ));
        }
        out.push(parse_posture(parser)?);
        if parser.take(b',') {
            continue;
        }
        if parser.take(b']') {
            return Ok(out);
        }
        return Err(MoiricRatchetError::invalid_json(
            "expected_delimiter",
            "expected ',' or ']' in postures array",
        ));
    }
}

/// Strictly decodes a bounded JSON object (`<= 16 MiB`) into lossless [`MoiricRatchetRequest`].
///
/// Complexity: `O(N)` time and space in `raw.len()`.
pub fn decode_moiric_ratchet_request_json(
    raw: &[u8],
) -> Result<MoiricRatchetRequest, MoiricRatchetError> {
    if raw.len() > MAX_MOIRIC_RATCHET_INPUT_BYTES {
        return Err(MoiricRatchetError::invalid_json(
            "input_too_large",
            format!(
                "input exceeds {} byte limit (got {} bytes)",
                MAX_MOIRIC_RATCHET_INPUT_BYTES,
                raw.len()
            ),
        ));
    }
    let text = std::str::from_utf8(raw).map_err(|e| {
        MoiricRatchetError::invalid_json("invalid_utf8", format!("input is not valid UTF-8: {e}"))
    })?;
    let mut parser = StrictJsonParser::new(text);
    let mut unpinned_power_verified = None;
    let mut incumbent = None;
    let mut candidate = None;
    let mut postures = None;
    parser.parse_object("moiric_ratchet_request", |p, key| {
        match key {
            "unpinned_power_verified" => {
                unpinned_power_verified = Some(p.parse_bool("unpinned_power_verified")?)
            }
            "incumbent" => incumbent = Some(parse_snapshot(p, "incumbent")?),
            "candidate" => candidate = Some(parse_snapshot(p, "candidate")?),
            "postures" => postures = Some(parse_postures(p)?),
            other => {
                return Err(MoiricRatchetError::invalid_json(
                    "unknown_field",
                    format!("unknown field `{other}` in moiric_ratchet_request"),
                ));
            }
        }
        Ok(())
    })?;
    if parser.peek().is_some() {
        return Err(MoiricRatchetError::invalid_json(
            "trailing_tokens",
            "unexpected trailing characters after JSON object",
        ));
    }
    Ok(MoiricRatchetRequest {
        unpinned_power_verified: req_field(unpinned_power_verified, "unpinned_power_verified")?,
        incumbent: req_field(incumbent, "incumbent")?,
        candidate: req_field(candidate, "candidate")?,
        postures: req_field(postures, "postures")?,
    })
}

/// Strictly decodes JSON bytes and evaluates the Moiric promotion ratchet & Pareto ranking.
///
/// Complexity: `O(N + P^2)` time and `O(N + P)` space.
pub fn decode_and_evaluate_moiric_ratchet_json(
    raw: &[u8],
) -> Result<MoiricRatchetReport, MoiricRatchetError> {
    let req = decode_moiric_ratchet_request_json(raw)?;
    evaluate_moiric_ratchet(&req)
}
