#![forbid(unsafe_code)]
//! Tier 1 Perspective Drilldowns (`t1-reliability`, `t1-ai-ml`, `t1-platform`, `t1-infra`, `t1-o11y`).

use super::framebuffer::FrameBuffer;
use super::render_t0::annotation_marker_cols;
use super::render_t2_views::{NO_HOSTS, NO_TRACES, NO_TRAJECTORIES, optional};
use super::theme;
use fabric_core::{ObservabilitySnapshot, Perspective};

/// Renders Tier 1 perspective view carrying active UTC `[from, to]` and `{env, region, service}` filters.
pub fn render_tier1(fb: &mut FrameBuffer, snap: &ObservabilitySnapshot, perspective: Perspective) {
    let cols = fb.cols;
    let rows = fb.rows;
    let dash_id = format!("t1-{}", perspective.as_str());

    // Header
    fb.fill_rect(0, 0, cols, 2, theme::BG_HEADER);
    let h1 = format!(
        " FABRIC O11Y | {} | TIER 1 {} ({dash_id}) | UTC {} [{}..{}] | env={} region={} svc={}",
        snap.source.label(),
        perspective.label(),
        snap.now_utc,
        snap.window_from_s,
        snap.window_to_s,
        snap.env,
        snap.region,
        snap.service
    );
    fb.put_str(0, 0, cols, &h1, theme::INK_PRIMARY, theme::BG_HEADER, true);
    fb.put_str(
        0,
        1,
        cols,
        " BREADCRUMB: T0 System Vital Signs > T1 Perspective | Synchronized Change Annotation Bus ACTIVE | [Esc] Back  [Enter] Tier 2 Drilldown",
        theme::INK_SECONDARY,
        theme::BG_HEADER,
        false,
    );

    // Top half: 3 expanded perspective panels side-by-side (rows 2..20)
    let top_h = 18.min(rows.saturating_sub(14));
    let panel_w = cols / 3;
    let persp_panels: Vec<_> = snap
        .panels
        .iter()
        .filter(|p| p.perspective == perspective)
        .take(3)
        .collect();

    for (idx, panel) in persp_panels.iter().enumerate() {
        let x = idx * panel_w;
        let sev_fg = theme::panel_color(panel);
        fb.draw_box(
            x,
            2,
            panel_w,
            top_h,
            &panel.title,
            theme::BORDER_FOCUS,
            theme::INK_PRIMARY,
            theme::BG_PANEL,
        );
        let inner_w = panel_w.saturating_sub(4);
        fb.put_str(
            x + 2,
            3,
            inner_w,
            &panel.headline,
            sev_fg,
            theme::BG_PANEL,
            true,
        );
        fb.put_str(
            x + 2,
            4,
            inner_w,
            &panel.subtitle,
            theme::INK_MUTED,
            theme::BG_PANEL,
            false,
        );

        if let Some(hist) = &panel.histogram {
            let hline = format!(
                "p50={}ms p95={}ms p99={}ms {}",
                hist.p50_us / 1_000,
                hist.p95_us / 1_000,
                hist.p99_us / 1_000,
                hist.exemplar_trace_id
            );
            fb.put_str(
                x + 2,
                5,
                inner_w,
                &hline,
                theme::INK_SECONDARY,
                theme::BG_PANEL,
                false,
            );
        }

        let chart_y = 6;
        let chart_h = top_h.saturating_sub(5);
        if chart_h > 0 && inner_w > 4 {
            let markers = annotation_marker_cols(snap, inner_w);
            if !panel.heatmap_rows.is_empty() {
                for (ri, row) in panel.heatmap_rows.iter().enumerate() {
                    let ry = chart_y + (ri * chart_h) / panel.heatmap_rows.len();
                    let lbl = panel.heatmap_labels.get(ri).map_or("", String::as_str);
                    let hot = row.last().is_some_and(|v| *v >= 90);
                    let fg = if hot {
                        theme::ACCENT_TICKET
                    } else {
                        theme::INK_MUTED
                    };
                    fb.put_str(x + 2, ry, 4, lbl, fg, theme::BG_PANEL, hot);
                }
                fb.draw_heatmap(
                    x + 6,
                    chart_y,
                    inner_w.saturating_sub(4),
                    chart_h,
                    &panel.heatmap_rows,
                    &markers,
                    theme::BG_PANEL,
                );
            } else {
                fb.draw_braille_sparkline(
                    x + 2,
                    chart_y,
                    inner_w,
                    chart_h,
                    &panel.series,
                    panel.scale_max,
                    &markers,
                    sev_fg,
                    theme::BG_PANEL,
                );
            }
        }
    }

    // Bottom half: Perspective Breakdown Table + Synchronized Change Annotations (rows 20..42)
    let bot_y = 2 + top_h;
    let footer_h = 3;
    let bot_h = rows.saturating_sub(bot_y + footer_h);
    let left_w = (cols * 2) / 3;
    let right_w = cols.saturating_sub(left_w);

    let table_title = match perspective {
        Perspective::AiMl => "AI TRAJECTORY & PROMPT BREAKDOWN (ENTER -> TIER 2)",
        Perspective::Infra => "NODE HARDWARE & JOURNAL BREAKDOWN (ENTER -> TIER 2)",
        _ => "TRACE EXEMPLAR HANDLES (ENTER -> TIER 2)",
    };
    fb.draw_box(
        0,
        bot_y,
        left_w,
        bot_h,
        table_title,
        theme::BORDER_SUBTLE,
        theme::INK_PRIMARY,
        theme::BG_PANEL,
    );

    let table_empty = match perspective {
        Perspective::AiMl => snap.ai_trajectories.is_empty(),
        Perspective::Infra => snap.hosts.is_empty(),
        _ => snap.traces.is_empty(),
    };
    if table_empty {
        fb.put_str(
            2,
            bot_y + 3,
            left_w - 4,
            match perspective {
                Perspective::AiMl => NO_TRAJECTORIES,
                Perspective::Infra => NO_HOSTS,
                _ => NO_TRACES,
            },
            theme::INK_MUTED,
            theme::BG_PANEL,
            false,
        );
    }

    match perspective {
        Perspective::AiMl => {
            let hdr =
                "SESSION      MODEL          PROMPT   TTFT(ms) TPOT(ms) SCHEMA  EVAL(%)  NOTE";
            fb.put_str(
                2,
                bot_y + 1,
                left_w - 4,
                hdr,
                theme::INK_PRIMARY,
                theme::BG_PANEL,
                true,
            );
            for (i, row) in snap.ai_trajectories.iter().enumerate() {
                let y = bot_y + 2 + i;
                if y >= bot_y + bot_h - 1 {
                    break;
                }
                let ok_s = if row.tool_schema_ok { "PASS" } else { "FAIL" };
                let fg = if row.tool_schema_ok {
                    theme::INK_PRIMARY
                } else {
                    theme::ACCENT_PAGE
                };
                let line = format!(
                    "{:<12} {:<14} {:<8} {:>8} {:>8} {:<7} {:>6}.{}%  {}",
                    row.session_id,
                    row.model_id,
                    row.prompt_version,
                    row.ttft_us / 1_000,
                    row.tpot_us / 1_000,
                    ok_s,
                    row.eval_score_bps / 100,
                    (row.eval_score_bps % 100) / 10,
                    row.note
                );
                fb.put_str(
                    2,
                    y,
                    left_w - 4,
                    &line,
                    fg,
                    theme::BG_PANEL,
                    !row.tool_schema_ok,
                );
            }
        }
        Perspective::Infra => {
            let hdr = "NODE       CPU_PSI MEM_PSI GPU_UTIL VRAM_FREE TEMP  KERNEL / JOURNAL";
            fb.put_str(
                2,
                bot_y + 1,
                left_w - 4,
                hdr,
                theme::INK_PRIMARY,
                theme::BG_PANEL,
                true,
            );
            for (i, h) in snap.hosts.iter().enumerate() {
                let y = bot_y + 2 + i;
                if y >= bot_y + bot_h - 1 {
                    break;
                }
                let gpu_hot = h.gpu_util_pct.is_some_and(|pct| pct >= 90);
                let fg = if gpu_hot {
                    theme::ACCENT_TICKET
                } else {
                    theme::INK_PRIMARY
                };
                let line = format!(
                    "{:<10} {:>6}% {:>6}% {:>8} {:>9} {:>4}  {}",
                    h.node_id,
                    h.cpu_psi_bps / 100,
                    h.mem_psi_bps / 100,
                    optional(h.gpu_util_pct, "%"),
                    optional(h.vram_free_mib, "MiB"),
                    optional(h.temp_c, "C"),
                    h.journal_line
                );
                fb.put_str(2, y, left_w - 4, &line, fg, theme::BG_PANEL, gpu_hot);
            }
        }
        _ => {
            let hdr =
                "TRACE_ID     SPAN   SERVICE        OPERATION                   DUR(ms)  STATUS";
            fb.put_str(
                2,
                bot_y + 1,
                left_w - 4,
                hdr,
                theme::INK_PRIMARY,
                theme::BG_PANEL,
                true,
            );
            for (i, sp) in snap.traces.iter().enumerate() {
                let y = bot_y + 2 + i;
                if y >= bot_y + bot_h - 1 {
                    break;
                }
                let line = format!(
                    "{:<12} {:<6} {:<14} {:<27} {:>7}  {}",
                    sp.trace_id,
                    sp.span_id,
                    sp.service,
                    sp.operation,
                    sp.duration_us / 1_000,
                    sp.status
                );
                fb.put_str(
                    2,
                    y,
                    left_w - 4,
                    &line,
                    theme::INK_PRIMARY,
                    theme::BG_PANEL,
                    false,
                );
            }
        }
    }

    // Right panel: Synchronized Change Annotations
    fb.draw_box(
        left_w,
        bot_y,
        right_w,
        bot_h,
        "CHANGE ANNOTATION BUS (SYNC)",
        theme::ACCENT_MARKER,
        theme::ACCENT_MARKER,
        theme::BG_PANEL,
    );
    let rw = right_w.saturating_sub(4);
    for (i, ann) in snap.annotations.iter().enumerate() {
        let y = bot_y + 1 + i * 3;
        if y + 2 >= bot_y + bot_h {
            break;
        }
        let rows_data = [
            (
                format!(
                    "│ {} [{}] {}",
                    ann.timestamp_utc,
                    ann.category.as_str(),
                    ann.artifact_ref
                ),
                theme::ACCENT_MARKER,
                true,
            ),
            (
                format!("  svc={} actor={}", ann.service, ann.actor),
                theme::INK_SECONDARY,
                false,
            ),
            (format!("  {}", ann.summary), theme::INK_MUTED, false),
        ];
        for (dy, (txt, fg, bold)) in rows_data.into_iter().enumerate() {
            fb.put_str(left_w + 2, y + dy, rw, &txt, fg, theme::BG_PANEL, bold);
        }
    }

    // Footer
    let fy = rows.saturating_sub(footer_h);
    fb.fill_rect(0, fy, cols, footer_h, theme::BG_HEADER);
    fb.put_str(
        0,
        fy + 1,
        cols,
        " [Esc] Return to T0 System Vital Signs   [t] Trace Waterfall   [a] AI Trajectory   [h] Host/GPU Stream   [d] Release Diff   [q] Quit",
        theme::INK_SECONDARY,
        theme::BG_HEADER,
        false,
    );
}
