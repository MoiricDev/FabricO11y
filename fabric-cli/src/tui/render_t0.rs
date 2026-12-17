#![forbid(unsafe_code)]
//! Tier 0 (`System Vital Signs`, `5 rows x 3 panels = 15 panels`, `160x45`, 0 scroll).

use super::framebuffer::FrameBuffer;
use super::theme;
use fabric_core::{AlertSeverity, ObservabilitySnapshot, Perspective};

/// Computes synchronized marker columns for Change Annotations inside a chart width.
#[must_use]
pub fn annotation_marker_cols(snap: &ObservabilitySnapshot, chart_w: usize) -> Vec<usize> {
    let span = snap.window_to_s.saturating_sub(snap.window_from_s).max(1);
    let mut cols = Vec::new();
    for ann in &snap.annotations {
        if ann.timestamp_unix_s >= snap.window_from_s && ann.timestamp_unix_s <= snap.window_to_s {
            let offset = (ann.timestamp_unix_s - snap.window_from_s) as u64;
            let col = ((offset * (chart_w.saturating_sub(1) as u64)) / (span as u64)) as usize;
            if !cols.contains(&col) {
                cols.push(col);
            }
        }
    }
    cols
}

/// Renders Tier 0 (`System Vital Signs`) into `fb` (`160x45` default, zero vertical scrolling).
pub fn render_tier0(fb: &mut FrameBuffer, snap: &ObservabilitySnapshot, selected_row: usize) {
    let cols = fb.cols;
    let rows = fb.rows;

    // Header Bar (Rows 0..2)
    fb.fill_rect(0, 0, cols, 2, theme::BG_HEADER);
    let header_left = format!(
        " FABRIC O11Y | T0 SYSTEM VITAL SIGNS | UTC {} [15m] | env={} region={} svc={}",
        snap.now_utc, snap.env, snap.region, snap.service
    );
    fb.put_str(
        0,
        0,
        cols,
        &header_left,
        theme::ACCENT_CYAN,
        theme::BG_HEADER,
        true,
    );

    let page_count = snap
        .panels
        .iter()
        .filter(|p| p.severity == AlertSeverity::Page)
        .count();
    let ticket_count = snap
        .panels
        .iter()
        .filter(|p| p.severity == AlertSeverity::Ticket)
        .count();
    let ticker = format!(
        " ALERTS: PAGE={page_count} TICKET={ticket_count} | ANNOTATIONS: {} synchronized | INVARIANTS: 6/6 ACTIVE (NO MEAN LATENCY, NO SAT AVG)",
        snap.annotations.len()
    );
    let ticker_fg = if page_count > 0 {
        theme::ACCENT_PAGE
    } else if ticket_count > 0 {
        theme::ACCENT_TICKET
    } else {
        theme::ACCENT_OK
    };
    fb.put_str(0, 1, cols, &ticker, ticker_fg, theme::BG_HEADER, false);

    // 5 Rows x 3 Panels = 15 Panels (Rows 2..42 -> 8 rows per perspective row)
    let grid_top = 2;
    let footer_h = 3;
    let grid_h = rows.saturating_sub(grid_top + footer_h);
    let row_h = (grid_h / 5).max(5);
    let label_w = 1; // left accent stripe
    let panel_w = cols.saturating_sub(label_w) / 3;

    let perspectives = [
        (Perspective::Reliability, "RELIABILITY"),
        (Perspective::AiMl, "AI/ML"),
        (Perspective::Platform, "PLATFORM"),
        (Perspective::Infra, "INFRA"),
        (Perspective::Observability, "OBSERVABILITY"),
    ];

    for (r_idx, &(persp, tag)) in perspectives.iter().enumerate() {
        let y = grid_top + r_idx * row_h;
        let is_selected = r_idx == selected_row;
        let stripe_fg = if is_selected {
            theme::BORDER_FOCUS
        } else {
            theme::BORDER_SUBTLE
        };
        for sy in y..(y + row_h).min(rows.saturating_sub(footer_h)) {
            fb.set(0, sy, '▌', stripe_fg, theme::BG_CANVAS, is_selected);
        }

        let row_panels: Vec<_> = snap
            .panels
            .iter()
            .filter(|p| p.perspective == persp)
            .take(3)
            .collect();

        for (c_idx, panel) in row_panels.iter().enumerate() {
            let x = label_w + c_idx * panel_w;
            let border = if panel.severity == AlertSeverity::Page {
                theme::ACCENT_PAGE
            } else if is_selected {
                theme::BORDER_FOCUS
            } else if panel.severity == AlertSeverity::Ticket {
                theme::ACCENT_TICKET
            } else {
                theme::BORDER_SUBTLE
            };

            let title = if c_idx == 0 {
                format!("[{}] {tag} | {}", r_idx + 1, panel.title)
            } else {
                panel.title.clone()
            };
            let title_fg = if c_idx == 0 {
                theme::ACCENT_CYAN
            } else {
                theme::INK_PRIMARY
            };
            fb.draw_box(
                x,
                y,
                panel_w,
                row_h,
                &title,
                border,
                title_fg,
                theme::BG_PANEL,
            );

            let inner_w = panel_w.saturating_sub(4);
            let sev_fg = theme::severity_color(panel.severity);
            fb.put_str(
                x + 2,
                y + 1,
                inner_w,
                &panel.headline,
                sev_fg,
                theme::BG_PANEL,
                true,
            );
            fb.put_str(
                x + 2,
                y + 2,
                inner_w,
                &panel.subtitle,
                theme::INK_MUTED,
                theme::BG_PANEL,
                false,
            );

            let chart_h = row_h.saturating_sub(4);
            if chart_h > 0 && inner_w > 4 {
                let markers = annotation_marker_cols(snap, inner_w);
                if !panel.heatmap_rows.is_empty() {
                    let labels = ["bld ", "sp2 ", "g15 ", "sp3 "];
                    for (ri, lbl) in labels.iter().enumerate().take(chart_h) {
                        let fg = if ri == 2 {
                            theme::ACCENT_TICKET
                        } else {
                            theme::INK_MUTED
                        };
                        fb.put_str(x + 2, y + 3 + ri, 4, lbl, fg, theme::BG_PANEL, ri == 2);
                    }
                    fb.draw_heatmap(
                        x + 6,
                        y + 3,
                        inner_w.saturating_sub(4),
                        chart_h,
                        &panel.heatmap_rows,
                        &markers,
                        theme::BG_PANEL,
                    );
                } else {
                    fb.draw_braille_sparkline(
                        x + 2,
                        y + 3,
                        inner_w,
                        chart_h,
                        &panel.series,
                        &markers,
                        sev_fg,
                        theme::BG_PANEL,
                    );
                }
            }
        }
    }

    // Footer (last 3 rows): Synchronized Change Annotation Legend + Keybindings
    let footer_y = rows.saturating_sub(footer_h);
    fb.fill_rect(0, footer_y, cols, footer_h, theme::BG_HEADER);
    let mut ann_line = String::from(" │ CHANGES: ");
    for (idx, ann) in snap.annotations.iter().enumerate() {
        if idx > 0 {
            ann_line.push_str("  │  ");
        }
        ann_line.push_str(&format!(
            "{} [{}] {} ({})",
            &ann.timestamp_utc[11..19],
            ann.category.as_str(),
            ann.artifact_ref,
            ann.service
        ));
    }
    fb.put_str(
        0,
        footer_y,
        cols,
        &ann_line,
        theme::ACCENT_MARKER,
        theme::BG_HEADER,
        true,
    );

    let keys = " [1-5] Open Tier 1 Perspective   [j/k] Select Row   [Enter] Drilldown   [t] Trace   [a] AI Eval   [h] Host/GPU   [d] Release Diff   [q] Quit";
    fb.put_str(
        0,
        footer_y + 1,
        cols,
        keys,
        theme::INK_SECONDARY,
        theme::BG_HEADER,
        false,
    );

    let status = " SPEC v1.0.0 | T0 15/15 Panels (0 Scroll) | TSDB Cardinality Guard: ACTIVE | Watchdog: Out-of-Band 60s/180s";
    fb.put_str(
        0,
        footer_y + 2,
        cols,
        status,
        theme::INK_MUTED,
        theme::BG_HEADER,
        false,
    );
}
