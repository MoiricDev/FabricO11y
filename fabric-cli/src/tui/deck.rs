#![forbid(unsafe_code)]
//! The dashboard behind the planet: large charts and rankings of what this host measured.

use super::ask::{Line, top_cpu, top_memory};
use super::console::item;
use super::framebuffer::FrameBuffer;
use super::planet::{clip, header};
use super::theme;
use super::world::{Kind, World};

const BG: super::theme::Rgb = theme::BG_PANEL;
const CHARTS: [&str; 4] = ["gpu", "cpu", "memory", "disk io"];

pub fn render_deck(fb: &mut FrameBuffer, world: &World) {
    header(fb, world);
    let (cols, rows) = (fb.cols, fb.rows);
    let shown: Vec<_> = CHARTS
        .iter()
        .filter_map(|label| world.meters.iter().find(|m| m.label == *label))
        .collect();
    let body = rows - 4;
    // Two across, unless the screen is wide enough to compare them side by side.
    let across = if cols >= 200 {
        shown.len().max(1)
    } else {
        shown.len().clamp(1, 2)
    };
    let lines = shown.len().div_ceil(across);
    let chart_h = (body * 3 / 5 / lines.max(1)).clamp(5, 16);
    for (i, m) in shown.iter().enumerate() {
        let (x, w) = column(cols, across, i % across);
        chart(fb, m, (x, 2 + i / across * chart_h, w, chart_h));
    }

    let top = 2 + lines * chart_h;
    let h = rows - top - 2;
    let Some(facts) = world.facts.as_deref() else {
        let why = world.error.as_deref().unwrap_or("no reading arrived");
        let text = format!("Fabric can't read this machine: {why}.");
        fb.put_str(
            3,
            top + 1,
            cols - 6,
            &text,
            theme::INK_PRIMARY,
            theme::BG_CANVAS,
            false,
        );
        return;
    };
    let wide = cols >= 120;
    let tables = if wide { 3 } else { 2 };
    list(
        fb,
        "CPU by program",
        &top_cpu(facts, h),
        column(cols, tables, 0),
        (top, h),
    );
    list(
        fb,
        "Memory by program",
        &top_memory(facts, h),
        column(cols, tables, 1),
        (top, h),
    );
    if wide {
        let parts: Vec<Line> = world
            .servers
            .iter()
            .filter(|s| matches!(s.kind, Kind::Mount | Kind::Model | Kind::Agent | Kind::Unit))
            .map(|s| Line::Item(s.name.clone(), s.value.clone(), s.load))
            .collect();
        list(
            fb,
            "Disks, models, and agents",
            &parts,
            column(cols, tables, 2),
            (top, h),
        );
    }
    let keys = "/ ask · 0 every panel · 1-5 by area · esc planet · q quit";
    let x = (cols - keys.chars().count()) / 2;
    fb.put_str(
        x,
        rows - 1,
        cols - x,
        keys,
        theme::INK_MUTED,
        theme::BG_CANVAS,
        false,
    );
}

/// Left edge and width of one of `count` equal columns.
fn column(cols: usize, count: usize, index: usize) -> (usize, usize) {
    let w = (cols - 2) / count;
    (1 + index * w, w - 1)
}

fn chart(
    fb: &mut FrameBuffer,
    m: &super::world::Meter,
    (x, y, w, h): (usize, usize, usize, usize),
) {
    fb.draw_box(
        x,
        y,
        w,
        h,
        m.label,
        theme::BORDER_SUBTLE,
        theme::INK_PRIMARY,
        BG,
    );
    let now = format!(" {} ", m.now);
    let at = x + w - now.chars().count() - 2;
    fb.put_str(at, y, w, &now, theme::ACCENT_OK, BG, true);
    fb.draw_braille_sparkline(
        x + 2,
        y + 1,
        w - 4,
        h - 2,
        &m.series,
        Some(m.full),
        &[],
        theme::ACCENT_OK,
        BG,
    );
    let range = m.range.map_or_else(
        || " no history yet ".into(),
        |(low, high)| {
            format!(
                " {} to {} in 15 min, of {} ",
                m.format(low),
                m.format(high),
                m.format(m.full)
            )
        },
    );
    fb.put_str(x + 2, y + h - 1, w - 4, &range, theme::INK_MUTED, BG, false);
}

fn list(
    fb: &mut FrameBuffer,
    title: &str,
    lines: &[Line],
    (x, w): (usize, usize),
    (y, h): (usize, usize),
) {
    fb.draw_box(
        x,
        y,
        w,
        h,
        title,
        theme::BORDER_SUBTLE,
        theme::INK_PRIMARY,
        BG,
    );
    if lines.is_empty() {
        let text = clip("Nothing to show yet.", w - 4);
        fb.put_str(x + 2, y + 1, w - 4, &text, theme::INK_MUTED, BG, false);
    }
    let rows = h.saturating_sub(2);
    for (i, line) in lines.iter().take(rows).enumerate() {
        if let Line::Item(name, value, share) = line {
            let name = fabric_core::sanitize_terminal_text(name);
            item(fb, (x + 2, y + 1 + i), w - 4, &name, value, *share, BG);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::live::TuiSource;

    #[test]
    fn the_dashboard_fits_every_size_and_a_blind_one_says_why() {
        let world = TuiSource::Demo.load_world();
        for (cols, rows) in [(80, 24), (100, 39), (160, 45), (240, 120)] {
            let mut fb = FrameBuffer::new(cols, rows);
            render_deck(&mut fb, &world);
            let text: String = fb.cells.iter().map(|c| c.ch).collect();
            for expected in [
                "DEMO DATA",
                "88%",
                "memory",
                "disk io",
                "rust-analyzer",
                "q quit",
            ] {
                assert!(text.contains(expected), "{cols}x{rows} lacks {expected}");
            }
        }
        let blind = World {
            error: Some("permission denied".into()),
            ..World::default()
        };
        let mut fb = FrameBuffer::new(80, 24);
        render_deck(&mut fb, &blind);
        let text: String = fb.cells.iter().map(|c| c.ch).collect();
        assert!(text.contains("permission denied"));
    }
}
