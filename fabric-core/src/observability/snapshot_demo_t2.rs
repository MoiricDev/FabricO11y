#![forbid(unsafe_code)]
//! Demo Tier 2 diagnostic rows (traces, AI trajectories, hosts, release diffs).

use super::{AiTrajectoryRow, ChangeCategory, HostGpuRow, ReleaseDiffRecord, TraceSpanRow};

pub(super) fn demo_traces() -> Vec<TraceSpanRow> {
    vec![
        TraceSpanRow {
            trace_id: "tr-9f4a21c8".into(),
            span_id: "sp-01".into(),
            depth: 0,
            service: "edge-proxy".into(),
            operation: "POST /v1/chat/completions".into(),
            start_us: 0,
            duration_us: 40_000,
            status: "200".into(),
            is_error: false,
        },
        TraceSpanRow {
            trace_id: "tr-9f4a21c8".into(),
            span_id: "sp-02".into(),
            depth: 1,
            service: "agent-router".into(),
            operation: "validate_tool_schema".into(),
            start_us: 2_000,
            duration_us: 6_000,
            status: "200".into(),
            is_error: false,
        },
        TraceSpanRow {
            trace_id: "tr-9f4a21c8".into(),
            span_id: "sp-03".into(),
            depth: 1,
            service: "inference-gw".into(),
            operation: "prefill_and_decode".into(),
            start_us: 8_000,
            duration_us: 30_000,
            status: "200".into(),
            is_error: false,
        },
        TraceSpanRow {
            trace_id: "tr-9f4a21c8".into(),
            span_id: "sp-04".into(),
            depth: 1,
            service: "fabric-store".into(),
            operation: "wal_append_exemplar".into(),
            start_us: 38_000,
            duration_us: 2_000,
            status: "200".into(),
            is_error: false,
        },
    ]
}

pub(super) fn demo_ai_trajectories() -> Vec<AiTrajectoryRow> {
    vec![
        AiTrajectoryRow {
            session_id: "sess-8812a".into(),
            model_id: "clotho-local".into(),
            prompt_version: "prm-v19".into(),
            ttft_us: 184_000,
            tpot_us: 14_200,
            tool_schema_ok: false,
            eval_score_bps: 7_420,
            note: "malformed tool_args JSON key".into(),
        },
        AiTrajectoryRow {
            session_id: "sess-8813b".into(),
            model_id: "clotho-local".into(),
            prompt_version: "prm-v18".into(),
            ttft_us: 61_000,
            tpot_us: 9_800,
            tool_schema_ok: true,
            eval_score_bps: 9_450,
            note: "nominal verified tool call".into(),
        },
        AiTrajectoryRow {
            session_id: "sess-8814c".into(),
            model_id: "lachesis-edge".into(),
            prompt_version: "prm-v18".into(),
            ttft_us: 44_000,
            tpot_us: 7_100,
            tool_schema_ok: true,
            eval_score_bps: 9_610,
            note: "nominal local edge serve".into(),
        },
    ]
}

pub(super) fn demo_hosts() -> Vec<HostGpuRow> {
    vec![
        HostGpuRow {
            node_id: "g15-01".into(),
            cpu_psi_bps: 1_800,
            mem_psi_bps: 1_100,
            gpu_util_pct: Some(94),
            vram_free_mib: Some(612),
            temp_c: Some(74),
            journal_line: "nvidia-uvm: 1350MHz nominal".into(),
        },
        HostGpuRow {
            node_id: "blade-01".into(),
            cpu_psi_bps: 420,
            mem_psi_bps: 310,
            gpu_util_pct: Some(31),
            vram_free_mib: Some(2_890),
            temp_c: Some(58),
            journal_line: "fabrico11y.slice RSS 64MiB ok".into(),
        },
        HostGpuRow {
            node_id: "spot-02".into(),
            cpu_psi_bps: 610,
            mem_psi_bps: 490,
            gpu_util_pct: Some(62),
            vram_free_mib: Some(11_420),
            temp_c: Some(63),
            journal_line: "fabric-collect: 256 rows ok".into(),
        },
        HostGpuRow {
            node_id: "spot-03".into(),
            cpu_psi_bps: 290,
            mem_psi_bps: 210,
            gpu_util_pct: Some(22),
            vram_free_mib: Some(14_100),
            temp_c: Some(52),
            journal_line: "fabric-collect: standby nominal".into(),
        },
    ]
}

pub(super) fn demo_release_diffs() -> Vec<ReleaseDiffRecord> {
    vec![
        ReleaseDiffRecord {
            artifact_ref: "rel-4821".into(),
            event_id: "01941234-5678-7001-8abc-012345678901".into(),
            category: ChangeCategory::Deploy,
            actor: "ci-bot".into(),
            summary: "Deploy inference-gw streaming batcher rollout".into(),
            error_bps_before: 10,
            error_bps_after: 14,
            p99_us_before: 34_000,
            p99_us_after: 42_000,
        },
        ReleaseDiffRecord {
            artifact_ref: "prm-v19".into(),
            event_id: "01941234-5678-7002-8def-012345678902".into(),
            category: ChangeCategory::PromptUpdate,
            actor: "ml-ops".into(),
            summary: "Update tool-call JSON schema prompt v19".into(),
            error_bps_before: 12,
            error_bps_after: 42,
            p99_us_before: 105_000,
            p99_us_after: 184_000,
        },
    ]
}
