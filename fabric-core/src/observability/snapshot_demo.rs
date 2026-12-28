#![forbid(unsafe_code)]
//! Deterministic multi-service, multi-model, multi-node demo snapshot generator.

use super::snapshot_demo_t2::{demo_ai_trajectories, demo_hosts, demo_release_diffs, demo_traces};
use super::{
    AlertSeverity, ChangeAnnotation, ChangeCategory, LatencyHistogramQuantiles,
    ObservabilitySnapshot, PanelTelemetry, Perspective, SnapshotSource,
};

#[allow(clippy::too_many_arguments)]
fn mk_panel(
    id: &str,
    title: &str,
    perspective: Perspective,
    headline: &str,
    subtitle: &str,
    severity: AlertSeverity,
    series: &[u64],
    histogram: Option<LatencyHistogramQuantiles>,
) -> PanelTelemetry {
    PanelTelemetry {
        panel_id: id.into(),
        title: title.into(),
        perspective,
        headline: headline.into(),
        subtitle: subtitle.into(),
        severity,
        series: series.to_vec(),
        scale_max: None,
        heatmap_rows: Vec::new(),
        heatmap_labels: Vec::new(),
        histogram,
        kpi_label: None,
        no_data: false,
    }
}

fn hist(p50: u64, p95: u64, p99: u64, tr: &str) -> Option<LatencyHistogramQuantiles> {
    Some(LatencyHistogramQuantiles {
        p50_us: p50,
        p95_us: p95,
        p99_us: p99,
        exemplar_trace_id: tr.into(),
    })
}

/// Generates a rich deterministic multi-service, multi-model, multi-node snapshot.
#[must_use]
pub fn demo_observability_snapshot() -> ObservabilitySnapshot {
    use AlertSeverity::{Ok, Ticket};
    use Perspective as P;

    let base_s = 1_797_527_100;
    let now_s = 1_797_528_000;
    let annotations = vec![
        ChangeAnnotation {
            event_id: "01941234-5678-7001-8abc-012345678901".into(),
            timestamp_utc: "2026-12-17T17:32:00Z".into(),
            timestamp_unix_s: base_s + 420,
            category: ChangeCategory::Deploy,
            env: "prod".into(),
            service: "inference-gw".into(),
            actor: "ci-bot".into(),
            artifact_ref: "rel-4821".into(),
            summary: "Deploy inference-gw streaming batcher rollout".into(),
        },
        ChangeAnnotation {
            event_id: "01941234-5678-7002-8def-012345678902".into(),
            timestamp_utc: "2026-12-17T17:37:00Z".into(),
            timestamp_unix_s: base_s + 720,
            category: ChangeCategory::PromptUpdate,
            env: "prod".into(),
            service: "agent-router".into(),
            actor: "ml-ops".into(),
            artifact_ref: "prm-v19".into(),
            summary: "Update tool-call JSON schema prompt v19".into(),
        },
    ];

    let mut gpu_panel = mk_panel(
        "t0-r4-c2",
        "GPU Util 2D Heatmap",
        P::Infra,
        "max 94% (g15-01)",
        "4 nodes | ░0-24 ▒25-49 ▓50-74 █75-100%",
        Ticket,
        &[],
        None,
    );
    gpu_panel.heatmap_rows = vec![
        vec![28, 30, 32, 35, 30, 28, 32, 35, 34, 30, 28, 31],
        vec![54, 56, 58, 60, 62, 64, 61, 63, 65, 62, 60, 62],
        vec![60, 62, 68, 72, 78, 84, 88, 91, 94, 93, 92, 94],
        vec![15, 18, 20, 22, 19, 21, 20, 22, 24, 21, 20, 19],
    ];
    gpu_panel.heatmap_labels = ["bld", "sp2", "g15", "sp3"].map(Into::into).to_vec();

    let mut panels = vec![
        mk_panel(
            "t0-r1-c1",
            "SLO Burn (1h/5m)",
            P::Reliability,
            "1.8x / 2.1x OK",
            "24h:1.2x budget:96.4%",
            Ok,
            &[
                11, 12, 12, 13, 14, 15, 16, 15, 18, 19, 21, 18, 17, 18, 18, 21,
            ],
            None,
        ),
        mk_panel(
            "t0-r1-c2",
            "HTTP 5xx Error Ratio",
            P::Reliability,
            "0.14% (14 bps)",
            "tr-e502a91f gw-prod",
            Ok,
            &[8, 9, 8, 10, 11, 10, 12, 15, 18, 16, 14, 13, 14, 15, 14, 14],
            None,
        ),
        mk_panel(
            "t0-r1-c3",
            "Latency p50/p95/p99",
            P::Reliability,
            "p99 40ms p50 11ms",
            "p95 26ms tr-9f4a21c8",
            Ok,
            &[
                28, 30, 29, 31, 34, 38, 40, 40, 39, 40, 39, 40, 40, 40, 39, 40,
            ],
            hist(11_000, 26_000, 40_000, "tr-9f4a21c8"),
        ),
        mk_panel(
            "t0-r2-c1",
            "AI TTFT/TPOT p99",
            P::AiMl,
            "TTFT 184ms TPOT 14ms",
            "clotho-local prm-v19",
            Ticket,
            &[
                95, 98, 102, 105, 110, 118, 140, 165, 172, 180, 188, 182, 179, 185, 184, 184,
            ],
            hist(62_000, 142_000, 184_000, "tr-a7e102bc"),
        ),
        mk_panel(
            "t0-r2-c2",
            "Tool Schema Err (5m)",
            P::AiMl,
            "0.42% (42 bps)",
            "5m proxy | prm-v19",
            Ok,
            &[
                10, 12, 11, 14, 15, 18, 22, 28, 35, 42, 46, 44, 41, 40, 42, 42,
            ],
            None,
        ),
        mk_panel(
            "t0-r2-c3",
            "Semantic Eval Lag (6h)",
            P::AiMl,
            "lag 480s drift +1.8%",
            "async eval 6h window",
            Ok,
            &[
                220, 240, 260, 290, 310, 340, 380, 410, 430, 450, 460, 470, 475, 480, 478, 480,
            ],
            None,
        ),
        mk_panel(
            "t0-r3-c1",
            "Queue Depth (Max)",
            P::Platform,
            "max 142 (shard-03)",
            "p99 118 | cap 512",
            Ok,
            &[
                40, 45, 52, 60, 74, 88, 95, 112, 128, 140, 148, 136, 132, 142, 139, 142,
            ],
            None,
        ),
        mk_panel(
            "t0-r3-c2",
            "Quota Util (Max)",
            P::Platform,
            "max 68.4%",
            "tenant-edge-02 | warn 85%",
            Ok,
            &[
                52, 54, 55, 57, 58, 60, 62, 64, 65, 66, 68, 67, 68, 69, 68, 68,
            ],
            None,
        ),
        mk_panel(
            "t0-r3-c3",
            "Scheduler Wait p99",
            P::Platform,
            "p99 8.4ms p50 1.2ms",
            "tr-3c81f01a worker-pool",
            Ok,
            &[
                42, 44, 46, 51, 55, 62, 70, 76, 82, 85, 81, 79, 83, 84, 82, 84,
            ],
            hist(1_200, 5_400, 8_400, "tr-3c81f01a"),
        ),
        mk_panel(
            "t0-r4-c1",
            "CPU/Mem PSI (Max)",
            P::Infra,
            "CPU 18% MEM 11%",
            "worst: g15-01 (no avg)",
            Ok,
            &[6, 7, 8, 9, 11, 13, 15, 17, 19, 18, 16, 17, 18, 19, 18, 18],
            None,
        ),
        gpu_panel,
        mk_panel(
            "t0-r4-c3",
            "VRAM Headroom (Min)",
            P::Infra,
            "min 612 MiB free",
            "g15-01 used 3484/4096 MiB",
            Ok,
            &[
                820, 810, 790, 760, 740, 710, 680, 650, 630, 620, 615, 612, 614, 612, 612, 612,
            ],
            None,
        ),
        mk_panel(
            "t0-r5-c1",
            "Ingest Drop Ratio",
            P::Observability,
            "0.00% (0 bps)",
            "cardinality rej: 3",
            Ok,
            &[0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            None,
        ),
        mk_panel(
            "t0-r5-c2",
            "Pipeline Lag p99",
            P::Observability,
            "p99 18ms p50 4ms",
            "tr-7b11c0de WAL 12%",
            Ok,
            &[
                12, 13, 14, 15, 16, 17, 18, 19, 18, 17, 18, 18, 17, 18, 18, 18,
            ],
            hist(4_000, 12_000, 18_000, "tr-7b11c0de"),
        ),
        mk_panel(
            "t0-r5-c3",
            "Watchdog (60s/180s)",
            P::Observability,
            "HEALTHY age 14s",
            "out-of-band page @180s",
            Ok,
            &[12, 24, 36, 48, 58, 4, 16, 28, 40, 52, 6, 18, 30, 42, 54, 14],
            None,
        ),
    ];

    for (idx, label) in [
        (0, "SLO"),
        (1, "5XX"),
        (2, "P99"),
        (3, "AI"),
        (10, "GPU"),
        (11, "VRAM"),
        (14, "WD"),
    ] {
        panels[idx].kpi_label = Some(label.into());
    }

    ObservabilitySnapshot {
        source: SnapshotSource::Demo,
        window_from_s: base_s,
        window_to_s: now_s,
        now_utc: "2026-12-17T17:40:00Z".into(),
        env: "prod".into(),
        region: "us-central1".into(),
        service: "all".into(),
        panels,
        annotations,
        traces: demo_traces(),
        ai_trajectories: demo_ai_trajectories(),
        hosts: demo_hosts(),
        release_diffs: demo_release_diffs(),
    }
}
