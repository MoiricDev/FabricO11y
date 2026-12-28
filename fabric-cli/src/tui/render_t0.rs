#![forbid(unsafe_code)]
//! Tier 0 (`System Vital Signs`, `5 rows x 3 panels = 15 panels`, full-viewport 0-scroll layout).

use super::framebuffer::FrameBuffer;
use super::theme;
use fabric_core::{AlertSeverity, ObservabilitySnapshot, Perspective, SnapshotSource};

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

fn severity_badge(sev: AlertSeverity) -> (&'static str, theme::Rgb, theme::Rgb) {
    match sev {
        AlertSeverity::Ok => (" OK ", theme::ACCENT_OK, theme::BG_HERO),
        AlertSeverity::Ticket => (" WARN ", theme::INK_DARK, theme::ACCENT_TICKET),
        AlertSeverity::Page => (" CRIT ", theme::INK_PRIMARY, theme::ACCENT_PAGE),
    }
}

/// Extracts a headline's primary measured value (drops scope words such as `min`/`p99`
/// and parenthetical node notes) so ribbon KPIs are complete yet compact.
fn kpi_measure(headline: &str) -> String {
    const SKIP: [&str; 7] = ["min", "max", "lag", "drift", "p50", "p95", "p99"];
    let core = headline.split(" (").next().unwrap_or(headline);
    let toks: Vec<&str> = core.split_whitespace().collect();
    let Some(pos) = toks
        .iter()
        .position(|t| !SKIP.contains(t) && t.chars().any(|c| c.is_ascii_digit()))
    else {
        return core.trim().to_string();
    };
    match toks.get(pos + 1).copied() {
        Some("MiB") => format!("{}M", toks[pos]),
        Some("GiB") => format!("{}G", toks[pos]),
        Some("KiB") => format!("{}K", toks[pos]),
        _ => toks[pos].to_string(),
    }
}

fn draw_global_vital_ribbon(fb: &mut FrameBuffer, snap: &ObservabilitySnapshot) {
    let cols = fb.cols;
    fb.fill_rect(0, 0, cols, 2, theme::BG_HEADER);
    let header_left = format!(
        " FABRIC O11Y │ T0 SYSTEM VITAL SIGNS │ UTC {} [{}m] │ env={} region={} svc={}",
        snap.now_utc,
        snap.window_to_s.saturating_sub(snap.window_from_s) / 60,
        snap.env,
        snap.region,
        snap.service
    );
    fb.put_str(
        0,
        0,
        cols,
        &header_left,
        theme::INK_PRIMARY,
        theme::BG_HEADER,
        true,
    );

    let page_n = snap
        .panels
        .iter()
        .filter(|p| p.severity == AlertSeverity::Page)
        .count();
    let warn_n = snap
        .panels
        .iter()
        .filter(|p| p.severity == AlertSeverity::Ticket)
        .count();

    let mut x = 1usize;
    let source_pill = format!(" {} ", snap.source.label());
    let source_bg = if snap.source == SnapshotSource::Daemon {
        theme::ACCENT_OK
    } else {
        theme::ACCENT_TICKET
    };
    fb.put_str(
        x,
        1,
        source_pill.len(),
        &source_pill,
        theme::INK_DARK,
        source_bg,
        true,
    );
    x += source_pill.len() + 2;

    let alert_pill = format!(" PAGE {page_n} · WARN {warn_n} ");
    let (a_fg, a_bg) = if page_n > 0 {
        (theme::INK_PRIMARY, theme::ACCENT_PAGE)
    } else if warn_n > 0 {
        (theme::INK_DARK, theme::ACCENT_TICKET)
    } else {
        (theme::ACCENT_OK, theme::BG_HERO)
    };
    fb.put_str(x, 1, alert_pill.len(), &alert_pill, a_fg, a_bg, true);
    x += alert_pill.len() + 2;

    // Clean, complete global hero KPIs; an over-long KPI is dropped whole, never clipped mid-word.
    let avail = cols.saturating_sub(x + 1);
    let mut summary = String::new();
    for p in snap.panels.iter().filter(|p| !p.no_data) {
        let Some(label) = p.kpi_label.as_deref() else {
            continue;
        };
        let value = if label == "WD" && p.headline.starts_with("HEALTHY") {
            format!("OK {}", p.headline.rsplit(' ').next().unwrap_or_default())
        } else {
            kpi_measure(&p.headline)
        };
        let kpi = format!("{label} {value}");
        let sep = if summary.is_empty() { 0 } else { 3 };
        if summary.chars().count() + sep + kpi.chars().count() > avail {
            break;
        }
        if sep > 0 {
            summary.push_str(" │ ");
        }
        summary.push_str(&kpi);
    }
    if !summary.is_empty() {
        fb.put_str(
            x,
            1,
            avail,
            &summary,
            theme::INK_PRIMARY,
            theme::BG_HEADER,
            true,
        );
    }
}

/// Renders Tier 0 (`System Vital Signs`) filling 100% of `fb` (`cols x rows`, zero scroll).
pub fn render_tier0(fb: &mut FrameBuffer, snap: &ObservabilitySnapshot, selected_row: usize) {
    let cols = fb.cols;
    let rows = fb.rows;
    draw_global_vital_ribbon(fb, snap);

    let grid_top = 2usize;
    let footer_h = 2usize;
    let grid_h = rows.saturating_sub(grid_top + footer_h);
    let base_row_h = (grid_h / 5).max(5);
    let extra_rows = grid_h.saturating_sub(base_row_h * 5);

    let label_w = 1usize;
    let usable_w = cols.saturating_sub(label_w);
    let base_col_w = usable_w / 3;
    let extra_cols = usable_w.saturating_sub(base_col_w * 3);

    let perspectives = [
        (Perspective::Reliability, "RELIABILITY"),
        (Perspective::AiMl, "AI/ML"),
        (Perspective::Platform, "PLATFORM"),
        (Perspective::Infra, "INFRA"),
        (Perspective::Observability, "OBSERVABILITY"),
    ];

    let mut y = grid_top;
    for (r_idx, &(persp, tag)) in perspectives.iter().enumerate() {
        let row_h = base_row_h + usize::from(r_idx < extra_rows);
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

        let mut x = label_w;
        for (c_idx, panel) in row_panels.iter().enumerate() {
            let panel_w = base_col_w + usize::from(c_idx < extra_cols);
            let border = if panel.severity == AlertSeverity::Page {
                theme::ACCENT_PAGE
            } else if panel.severity == AlertSeverity::Ticket {
                theme::ACCENT_TICKET
            } else if is_selected {
                theme::BORDER_FOCUS
            } else {
                theme::BORDER_SUBTLE
            };

            let title = if c_idx == 0 {
                format!("[{}] {tag} · {}", r_idx + 1, panel.title)
            } else {
                panel.title.clone()
            };
            let title_fg = if c_idx == 0 {
                theme::INK_PRIMARY
            } else {
                theme::INK_SECONDARY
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

            // Right-aligned crisp status badge on top border
            let (badge, b_fg, b_bg) = if panel.no_data {
                (" NO DATA ", theme::INK_MUTED, theme::BG_HERO)
            } else {
                severity_badge(panel.severity)
            };
            if panel_w > badge.len() + 6 {
                fb.put_str(
                    x + panel_w - badge.len() - 2,
                    y,
                    badge.len(),
                    badge,
                    b_fg,
                    b_bg,
                    true,
                );
            }

            let inner_w = panel_w.saturating_sub(4);
            let sev_fg = theme::panel_color(panel);

            // Tier 1 of panel: Elevated bold Hero KPI bar with status left accent
            if row_h >= 4 && inner_w > 4 {
                fb.fill_rect(x + 2, y + 1, inner_w, 1, theme::BG_HERO);
                fb.set(x + 1, y + 1, '┃', sev_fg, theme::BG_PANEL, true);
                let hero_fg = if panel.severity == AlertSeverity::Ok && !panel.no_data {
                    theme::INK_PRIMARY
                } else {
                    sev_fg
                };
                let hero = format!(" {} ", panel.headline);
                fb.put_str(x + 2, y + 1, inner_w, &hero, hero_fg, theme::BG_HERO, true);
            }

            // Tier 2 of panel: Single concise dim metadata line
            if row_h >= 5 && inner_w > 4 {
                fb.put_str(
                    x + 2,
                    y + 2,
                    inner_w,
                    &panel.subtitle,
                    theme::INK_MUTED,
                    theme::BG_PANEL,
                    false,
                );
            }

            // Tier 3 of panel: Breathing room + capped 4-row muted sparkline or 4-stop heatmap
            let pad_row = usize::from(row_h >= 10);
            let chart_y = y + 3 + pad_row;
            let avail_chart_h = (y + row_h - 1).saturating_sub(chart_y);
            let chart_h = avail_chart_h.min(5);
            if chart_h > 0 && inner_w > 6 {
                if !panel.heatmap_rows.is_empty() {
                    let hm_h = chart_h.min(panel.heatmap_rows.len());
                    let hm_w = inner_w.saturating_sub(8);
                    for (ri, row_pct) in panel.heatmap_rows.iter().enumerate().take(hm_h) {
                        let lbl = panel.heatmap_labels.get(ri).map_or("", String::as_str);
                        let latest = row_pct.last().copied().unwrap_or(0);
                        let fg = if latest >= 90 {
                            theme::ACCENT_TICKET
                        } else {
                            theme::INK_MUTED
                        };
                        let tag = format!("{lbl} {latest}% ");
                        fb.put_str(
                            x + 2,
                            chart_y + ri,
                            8,
                            &tag,
                            fg,
                            theme::BG_PANEL,
                            latest >= 90,
                        );
                    }
                    let markers = annotation_marker_cols(snap, hm_w);
                    fb.draw_heatmap(
                        x + 10,
                        chart_y,
                        hm_w,
                        hm_h,
                        &panel.heatmap_rows,
                        &markers,
                        theme::BG_PANEL,
                    );
                } else {
                    let sp_fg = theme::sparkline_color(panel.severity);
                    let markers = annotation_marker_cols(snap, inner_w);
                    fb.draw_braille_sparkline(
                        x + 2,
                        chart_y,
                        inner_w,
                        chart_h,
                        &panel.series,
                        panel.scale_max,
                        &markers,
                        sp_fg,
                        theme::BG_PANEL,
                    );
                }
            }
            x += panel_w;
        }
        y += row_h;
    }

    // Compact footer on row rows - 2 plus a BG_CANVAS bottom bezel safe margin on rows - 1.
    let footer_y = rows.saturating_sub(2);
    fb.fill_rect(0, footer_y, cols, 1, theme::BG_HEADER);
    fb.fill_rect(0, rows.saturating_sub(1), cols, 1, theme::BG_CANVAS);
    let mut ann_short = String::new();
    if snap.annotations.is_empty() {
        ann_short.push_str("none in window");
    }
    for (idx, ann) in snap.annotations.iter().enumerate() {
        if idx > 0 {
            ann_short.push_str(" · ");
        }
        ann_short.push_str(&format!(
            "{} {}",
            ann.timestamp_utc.get(11..19).unwrap_or("?"),
            ann.artifact_ref
        ));
    }
    let footer = format!(
        " CHANGES: {ann_short}  │  [1-5] Tier 1  [j/k] Row  [Enter] Drilldown  [t] Trace  [a] AI  [h] Host  [d] Diff  [q] Quit"
    );
    fb.put_str(
        0,
        footer_y,
        cols,
        &footer,
        theme::INK_MUTED,
        theme::BG_HEADER,
        false,
    );
}
