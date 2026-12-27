#![forbid(unsafe_code)]
//! Tier 2 Deep Diagnostic Drilldowns:
//! - Trace Waterfall (`trace_id`)
//! - AI Trajectory / Eval Viewer (`model_id`, `prompt_version`, `session_id`)
//! - Live Host/GPU + Journal/Kernel Stream (`node_id`)
//! - Release Diff (`artifact_ref`)

use super::framebuffer::FrameBuffer;
use super::render_t2_views::{
    render_ai_trajectory, render_host_gpu, render_release_diff, render_trace_waterfall,
};
use super::theme;
use fabric_core::{ObservabilitySnapshot, Perspective};

/// Four Tier 2 diagnostic drilldown views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrilldownKind {
    Trace,
    AiTrajectory,
    HostGpu,
    ReleaseDiff,
}

impl DrilldownKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "trace" => Some(Self::Trace),
            "ai-trajectory" | "ai_trajectory" | "ai" => Some(Self::AiTrajectory),
            "host-gpu" | "host_gpu" | "host" => Some(Self::HostGpu),
            "release-diff" | "release_diff" | "release" => Some(Self::ReleaseDiff),
            _ => None,
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Trace => "TRACE WATERFALL (EXEMPLAR DRILLDOWN)",
            Self::AiTrajectory => "AI TRAJECTORY & EVAL VIEWER",
            Self::HostGpu => "LIVE HOST / GPU + JOURNAL STREAM",
            Self::ReleaseDiff => "RELEASE DIFF & CHANGE CORRELATION",
        }
    }
}

/// Renders one Tier 2 diagnostic drilldown view into `fb`.
pub fn render_tier2(fb: &mut FrameBuffer, snap: &ObservabilitySnapshot, kind: DrilldownKind) {
    let cols = fb.cols;
    let rows = fb.rows;

    fb.fill_rect(0, 0, cols, 2, theme::BG_HEADER);
    let h1 = format!(
        " FABRIC O11Y | {} | TIER 2 {} | UTC {} | env={} region={}",
        snap.source.label(),
        kind.title(),
        snap.now_utc,
        snap.env,
        snap.region
    );
    fb.put_str(0, 0, cols, &h1, theme::ACCENT_CYAN, theme::BG_HEADER, true);
    fb.put_str(
        0,
        1,
        cols,
        " BREADCRUMB: T0 Vital Signs > T1 Perspective > T2 Deep Diagnostic | Unbounded attributes routed safely to traces/logs/exemplars",
        theme::INK_SECONDARY,
        theme::BG_HEADER,
        false,
    );

    let body_h = rows.saturating_sub(5);
    let top_h = (body_h * 3) / 5;
    let bot_y = 2 + top_h;
    let bot_h = body_h.saturating_sub(top_h);

    fb.draw_box(
        0,
        2,
        cols,
        top_h,
        kind.title(),
        theme::BORDER_FOCUS,
        theme::ACCENT_CYAN,
        theme::BG_PANEL,
    );

    match kind {
        DrilldownKind::Trace => render_trace_waterfall(fb, snap, 4, cols.saturating_sub(4)),
        DrilldownKind::AiTrajectory => render_ai_trajectory(fb, snap, 4, cols.saturating_sub(4)),
        DrilldownKind::HostGpu => render_host_gpu(fb, snap, 4, cols.saturating_sub(4)),
        DrilldownKind::ReleaseDiff => render_release_diff(fb, snap, 4, cols.saturating_sub(4)),
    }

    let latency = snap
        .panels
        .iter()
        .filter(|p| p.perspective == Perspective::Reliability)
        .find_map(|p| p.histogram.as_ref())
        .map_or_else(
            || "SPAN LATENCY: no data".to_owned(),
            |h| {
                format!(
                    "SPAN LATENCY: p50={}ms  p95={}ms  p99={}ms",
                    h.p50_us / 1_000,
                    h.p95_us / 1_000,
                    h.p99_us / 1_000
                )
            },
        );
    let left_w = cols / 2;
    let right_w = cols.saturating_sub(left_w);
    fb.draw_box(
        0,
        bot_y,
        left_w,
        bot_h,
        "EXEMPLAR CONTEXT & INVARIANT STATUS",
        theme::BORDER_SUBTLE,
        theme::INK_PRIMARY,
        theme::BG_PANEL,
    );
    fb.put_str(
        2,
        bot_y + 2,
        left_w - 4,
        &format!(
            "TRACE_ID: {}  |  ENV: {}  |  REGION: {}",
            snap.traces.first().map_or("none", |t| t.trace_id.as_str()),
            snap.env,
            snap.region
        ),
        theme::ACCENT_CYAN,
        theme::BG_PANEL,
        true,
    );
    fb.put_str(
        2,
        bot_y + 4,
        left_w - 4,
        "CARDINALITY GUARD: trace_id, span_id, session_id, prompt_hash -> TRACES/LOGS ONLY",
        theme::ACCENT_OK,
        theme::BG_PANEL,
        false,
    );
    fb.put_str(
        2,
        bot_y + 6,
        left_w - 4,
        &latency,
        theme::INK_SECONDARY,
        theme::BG_PANEL,
        false,
    );
    fb.put_str(
        2,
        bot_y + 8,
        8,
        "LEGEND: ",
        theme::INK_MUTED,
        theme::BG_PANEL,
        false,
    );
    fb.set(
        10,
        bot_y + 8,
        '█',
        theme::ACCENT_CYAN,
        theme::BG_PANEL,
        false,
    );
    fb.put_str(
        11,
        bot_y + 8,
        13,
        " Root Span   ",
        theme::INK_SECONDARY,
        theme::BG_PANEL,
        false,
    );
    fb.set(24, bot_y + 8, '█', theme::ACCENT_OK, theme::BG_PANEL, false);
    fb.put_str(
        25,
        bot_y + 8,
        14,
        " Child Span   ",
        theme::INK_SECONDARY,
        theme::BG_PANEL,
        false,
    );
    fb.set(
        39,
        bot_y + 8,
        '█',
        theme::ACCENT_PAGE,
        theme::BG_PANEL,
        false,
    );
    fb.put_str(
        40,
        bot_y + 8,
        14,
        " Error       ",
        theme::INK_SECONDARY,
        theme::BG_PANEL,
        false,
    );

    fb.draw_box(
        left_w,
        bot_y,
        right_w,
        bot_h,
        "SYNCHRONIZED CHANGE ANNOTATIONS (CORRELATED)",
        theme::ACCENT_MARKER,
        theme::ACCENT_MARKER,
        theme::BG_PANEL,
    );
    for (i, ann) in snap.annotations.iter().enumerate() {
        let ay = bot_y + 2 + i * 3;
        if ay + 1 >= bot_y + bot_h - 1 {
            break;
        }
        let l1 = format!(
            "│ {} [{}] {} ({})",
            ann.timestamp_utc,
            ann.category.as_str(),
            ann.artifact_ref,
            ann.service
        );
        let l2 = format!("  actor={} | {}", ann.actor, ann.summary);
        fb.put_str(
            left_w + 2,
            ay,
            right_w - 4,
            &l1,
            theme::ACCENT_MARKER,
            theme::BG_PANEL,
            true,
        );
        fb.put_str(
            left_w + 2,
            ay + 1,
            right_w - 4,
            &l2,
            theme::INK_SECONDARY,
            theme::BG_PANEL,
            false,
        );
    }

    let fy = rows.saturating_sub(3);
    fb.fill_rect(0, fy, cols, 3, theme::BG_HEADER);
    fb.put_str(
        0,
        fy + 1,
        cols,
        " [Esc] Back to Tier 1   [0] Tier 0 Vital Signs   [t] Trace   [a] AI Trajectory   [h] Host/GPU   [d] Release Diff   [q] Quit",
        theme::INK_SECONDARY,
        theme::BG_HEADER,
        false,
    );
}
