#![forbid(unsafe_code)]
//! Tier 2 drilldown sub-views (Trace Waterfall, AI Trajectory, Host/GPU, Release Diff).

use super::framebuffer::FrameBuffer;
use super::theme;
use fabric_core::ObservabilitySnapshot;

pub(super) const NO_TRACES: &str =
    "no data: no spans were ingested in this window (send them to ingest.sock or Spindle)";
pub(super) const NO_TRAJECTORIES: &str =
    "no data: no collector reports model latency, tool schema, or eval results";
pub(super) const NO_HOSTS: &str = "no data: host telemetry could not be read";
const NO_RELEASE_DIFFS: &str =
    "no data: no collector compares error rate and latency around a release";

/// Formats an optional reading, showing `-` when the device does not report it.
pub(super) fn optional<T: std::fmt::Display>(value: Option<T>, unit: &str) -> String {
    value.map_or_else(|| "-".into(), |v| format!("{v}{unit}"))
}

fn note_no_data(fb: &mut FrameBuffer, empty: bool, start_y: usize, w: usize, note: &str) {
    if empty {
        fb.put_str(
            2,
            start_y + 3,
            w,
            note,
            theme::INK_MUTED,
            theme::BG_PANEL,
            false,
        );
    }
}

pub fn render_trace_waterfall(
    fb: &mut FrameBuffer,
    snap: &ObservabilitySnapshot,
    start_y: usize,
    w: usize,
) {
    let total_us = snap
        .traces
        .iter()
        .map(|s| s.start_us + s.duration_us)
        .max()
        .unwrap_or(1)
        .max(1);
    let total_ms = total_us / 1_000;
    fb.put_str(
        2,
        start_y,
        w,
        "SPAN   SERVICE        OPERATION                   STATUS   DUR(ms)  TIMELINE WATERFALL (ms)",
        theme::INK_PRIMARY,
        theme::BG_PANEL,
        true,
    );
    if snap.traces.is_empty() {
        note_no_data(fb, true, start_y, w, NO_TRACES);
        return;
    }
    let bar_w = w.saturating_sub(70).max(20);
    let ticks = [
        (0usize, "0ms".to_string()),
        (bar_w / 4, format!("{}ms", total_ms / 4)),
        (bar_w / 2, format!("{}ms", total_ms / 2)),
        ((bar_w * 3) / 4, format!("{}ms", (total_ms * 3) / 4)),
        (bar_w.saturating_sub(4), format!("{total_ms}ms")),
    ];
    for (offset, label) in ticks {
        fb.put_str(
            72 + offset,
            start_y + 1,
            bar_w.saturating_sub(offset),
            &label,
            theme::INK_MUTED,
            theme::BG_PANEL,
            false,
        );
    }

    for (i, sp) in snap.traces.iter().enumerate() {
        let y = start_y + 3 + i * 2;
        let has_sibling_after = snap.traces.get(i + 1..).is_some_and(|rest| {
            rest.iter()
                .take_while(|n| n.depth >= sp.depth)
                .any(|n| n.depth == sp.depth)
        });
        let prefix = if sp.depth == 0 {
            String::new()
        } else {
            let indent = "  ".repeat(usize::from(sp.depth.saturating_sub(1)));
            let branch = if has_sibling_after {
                "├─ "
            } else {
                "└─ "
            };
            format!("{indent}{branch}")
        };
        let op = format!("{prefix}{}", sp.operation);
        let left = format!(
            "{:<6} {:<14} {:<27} {:<6} {:>7}  ",
            sp.span_id,
            sp.service,
            op,
            sp.status,
            sp.duration_us / 1_000
        );
        let fg = if sp.is_error {
            theme::ACCENT_PAGE
        } else {
            theme::INK_PRIMARY
        };
        fb.put_str(2, y, 70, &left, fg, theme::BG_PANEL, sp.depth == 0);

        let bar_start = ((sp.start_us * bar_w as u64) / total_us) as usize;
        let bar_len = ((sp.duration_us * bar_w as u64) / total_us).max(1) as usize;
        let bar_color = if sp.is_error {
            theme::ACCENT_PAGE
        } else if sp.depth == 0 {
            theme::INK_PRIMARY
        } else {
            theme::ACCENT_OK
        };
        for bx in 0..bar_w {
            let ch = if bx >= bar_start && bx < bar_start + bar_len {
                '█'
            } else {
                '·'
            };
            let c = if ch == '█' {
                bar_color
            } else {
                theme::BORDER_SUBTLE
            };
            fb.set(2 + 70 + bx, y, ch, c, theme::BG_PANEL, false);
        }
    }
}

pub fn render_ai_trajectory(
    fb: &mut FrameBuffer,
    snap: &ObservabilitySnapshot,
    start_y: usize,
    w: usize,
) {
    fb.put_str(
        2,
        start_y,
        w,
        "SESSION_ID   MODEL_ID     PROMPT_VER  TTFT(ms)  TPOT(ms)  TOOL_SCHEMA  EVAL_SCORE  NOTE",
        theme::INK_PRIMARY,
        theme::BG_PANEL,
        true,
    );
    note_no_data(
        fb,
        snap.ai_trajectories.is_empty(),
        start_y,
        w,
        NO_TRAJECTORIES,
    );
    for (i, row) in snap.ai_trajectories.iter().enumerate() {
        let y = start_y + 2 + i * 2;
        let schema = if row.tool_schema_ok {
            "VALID"
        } else {
            "MALFORMED"
        };
        let fg = if row.tool_schema_ok {
            theme::INK_PRIMARY
        } else {
            theme::ACCENT_PAGE
        };
        let line = format!(
            "{:<12} {:<12} {:<10} {:>8}  {:>8}  {:<11}  {:>7}.{}%  {}",
            row.session_id,
            row.model_id,
            row.prompt_version,
            row.ttft_us / 1_000,
            row.tpot_us / 1_000,
            schema,
            row.eval_score_bps / 100,
            (row.eval_score_bps % 100) / 10,
            row.note
        );
        fb.put_str(2, y, w, &line, fg, theme::BG_PANEL, !row.tool_schema_ok);
    }
}

pub fn render_host_gpu(
    fb: &mut FrameBuffer,
    snap: &ObservabilitySnapshot,
    start_y: usize,
    w: usize,
) {
    fb.put_str(
        2,
        start_y,
        w,
        "NODE_ID    CPU_PSI  MEM_PSI  GPU_UTIL  VRAM_FREE  TEMP   LIVE KERNEL / JOURNAL STREAM",
        theme::INK_PRIMARY,
        theme::BG_PANEL,
        true,
    );
    note_no_data(fb, snap.hosts.is_empty(), start_y, w, NO_HOSTS);
    for (i, h) in snap.hosts.iter().enumerate() {
        let y = start_y + 2 + i * 2;
        let gpu_hot = h.gpu_util_pct.is_some_and(|pct| pct >= 90);
        let fg = if gpu_hot {
            theme::ACCENT_TICKET
        } else {
            theme::INK_PRIMARY
        };
        let line = format!(
            "{:<10} {:>6}%  {:>6}%  {:>8}  {:>9}  {:>4}   {}",
            h.node_id,
            h.cpu_psi_bps / 100,
            h.mem_psi_bps / 100,
            optional(h.gpu_util_pct, "%"),
            optional(h.vram_free_mib, "MiB"),
            optional(h.temp_c, "C"),
            h.journal_line
        );
        fb.put_str(2, y, w, &line, fg, theme::BG_PANEL, gpu_hot);
    }
}

pub fn render_release_diff(
    fb: &mut FrameBuffer,
    snap: &ObservabilitySnapshot,
    start_y: usize,
    w: usize,
) {
    fb.put_str(
        2,
        start_y,
        w,
        "ARTIFACT_REF  CATEGORY       ACTOR    5xx(BEFORE->AFTER)  p99_ms(BEFORE->AFTER)  SUMMARY",
        theme::ACCENT_MARKER,
        theme::BG_PANEL,
        true,
    );
    note_no_data(
        fb,
        snap.release_diffs.is_empty(),
        start_y,
        w,
        NO_RELEASE_DIFFS,
    );
    for (i, d) in snap.release_diffs.iter().enumerate() {
        let y = start_y + 2 + i * 3;
        let line = format!(
            "{:<13} {:<14} {:<8} {:>4}bps -> {:<4}bps    {:>4}ms -> {:<4}ms       {}",
            d.artifact_ref,
            d.category.as_str(),
            d.actor,
            d.error_bps_before,
            d.error_bps_after,
            d.p99_us_before / 1_000,
            d.p99_us_after / 1_000,
            d.summary
        );
        let fg = if d.error_bps_after > d.error_bps_before * 2 {
            theme::ACCENT_PAGE
        } else {
            theme::INK_PRIMARY
        };
        fb.put_str(2, y, w, &line, fg, theme::BG_PANEL, true);
        let id_line = format!("  event_id (UUID-v7): {}", d.event_id);
        fb.put_str(
            2,
            y + 1,
            w,
            &id_line,
            theme::INK_MUTED,
            theme::BG_PANEL,
            false,
        );
    }
}
