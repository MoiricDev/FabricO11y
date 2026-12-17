#![forbid(unsafe_code)]
//! Tier 2 drilldown sub-views (Trace Waterfall, AI Trajectory, Host/GPU, Release Diff).

use super::framebuffer::FrameBuffer;
use super::theme;
use fabric_core::ObservabilitySnapshot;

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
        theme::ACCENT_CYAN,
        theme::BG_PANEL,
        true,
    );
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
            sp.status_code,
            sp.duration_us / 1_000
        );
        let fg = if sp.status_code >= 500 {
            theme::ACCENT_PAGE
        } else {
            theme::INK_PRIMARY
        };
        fb.put_str(2, y, 70, &left, fg, theme::BG_PANEL, sp.depth == 0);

        let bar_start = ((sp.start_us * bar_w as u64) / total_us) as usize;
        let bar_len = ((sp.duration_us * bar_w as u64) / total_us).max(1) as usize;
        let bar_color = if sp.status_code >= 500 {
            theme::ACCENT_PAGE
        } else if sp.depth == 0 {
            theme::ACCENT_CYAN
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
        theme::ACCENT_AI,
        theme::BG_PANEL,
        true,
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
        theme::ACCENT_CYAN,
        theme::BG_PANEL,
        true,
    );
    for (i, h) in snap.hosts.iter().enumerate() {
        let y = start_y + 2 + i * 2;
        let fg = if h.gpu_util_pct >= 90 {
            theme::ACCENT_TICKET
        } else {
            theme::INK_PRIMARY
        };
        let line = format!(
            "{:<10} {:>6}%  {:>6}%  {:>7}%  {:>6}MiB  {:>3}C   {}",
            h.node_id,
            h.cpu_psi_bps / 100,
            h.mem_psi_bps / 100,
            h.gpu_util_pct,
            h.vram_free_mib,
            h.temp_c,
            h.journal_line
        );
        fb.put_str(2, y, w, &line, fg, theme::BG_PANEL, h.gpu_util_pct >= 90);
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
