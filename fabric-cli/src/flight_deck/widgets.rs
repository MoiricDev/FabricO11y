//! The pieces a section is drawn from: gauge, history and field grid.

use super::framebuffer::FrameBuffer;
use super::theme::{self, tone_color};
use fabric_core::flight_deck::{Field, Gauge, Section, Trend};

pub(super) const LABEL_W: usize = 11;
/// Label, value and the gap to the next cell.
const CELL_W: usize = 25;

/// A horizontal bar whose free end shows the floor and the hard reserve.
pub(super) fn draw_gauge(fb: &mut FrameBuffer, x: usize, y: usize, w: usize, gauge: &Gauge) {
    let numbers = format!("{}/{} MiB", gauge.used, gauge.total);
    let captions = [
        format!(
            "{}, floor {}, reserve {}",
            gauge.caption, gauge.floor, gauge.reserve
        ),
        gauge.caption.clone(),
    ];
    fb.text(x, y, LABEL_W, &gauge.label, theme::MUTED);
    let bar_x = x + LABEL_W + 1;
    let spare = w.saturating_sub(LABEL_W + numbers.len() + 5);
    let caption = captions
        .iter()
        .find(|caption| caption.len() + 20 <= spare)
        .unwrap_or(&captions[1]);
    let bar_w = spare.saturating_sub(caption.len()).min(64);
    let total = gauge.total.max(1);
    let color = tone_color(gauge.health.into());
    for col in 0..bar_w {
        // Judge each cell by the amount at its left edge, so any use shows.
        let at = total * col as u64 / bar_w as u64;
        let (glyph, fg) = if at < gauge.used {
            ("━", color)
        } else if at >= total.saturating_sub(gauge.reserve) {
            ("×", theme::BAD)
        } else if at >= total.saturating_sub(gauge.floor) {
            ("·", theme::ACCENT)
        } else {
            ("─", theme::FILL)
        };
        fb.text(bar_x + col, y, 1, glyph, fg);
    }
    let after = bar_x + bar_w + 2;
    let after = fb.text(after, y, numbers.len(), &numbers, color) + 2;
    fb.text(after, y, caption.len(), caption, theme::MUTED);
}

/// Histories with something to draw.
pub(super) fn trends(section: &Section) -> impl Iterator<Item = &Trend> {
    section.trends.iter().filter(|trend| trend.series.len() > 1)
}

/// A one-row history. It stays muted, because the fields carry the readings.
pub(super) fn draw_trend(fb: &mut FrameBuffer, x: usize, y: usize, w: usize, trend: &Trend) {
    const CAPTION_W: usize = 24;
    fb.text(x, y, LABEL_W, &trend.label, theme::MUTED);
    let bar_x = x + LABEL_W + 1;
    let width = w
        .saturating_sub(LABEL_W + 2 + CAPTION_W)
        .min(trend.series.len());
    fb.sparkline(bar_x, y, width, &trend.series, theme::MUTED);
    fb.text(
        bar_x + width + 1,
        y,
        CAPTION_W,
        &trend.caption,
        theme::MUTED,
    );
}

/// Cells across, and the width of each, for a content width.
fn grid(w: usize) -> (usize, usize) {
    let columns = (w / CELL_W).max(1);
    (columns, w / columns)
}

fn cell_span(field: &Field, columns: usize, cell_w: usize) -> usize {
    let label_w = field.label.chars().count().max(LABEL_W);
    let need = label_w + 1 + field.value.chars().count() + 1;
    need.div_ceil(cell_w).clamp(1, columns)
}

fn draw_field(fb: &mut FrameBuffer, x: usize, y: usize, w: usize, field: &Field) {
    let end = fb.text(x, y, w, &field.label, theme::MUTED);
    let value_x = (end + 1).max(x + LABEL_W + 1);
    let room = (x + w).saturating_sub(value_x + 1);
    fb.text(value_x, y, room, &field.value, tone_color(field.tone));
}

/// Fills a grid left to right and returns how many fields didn't fit.
pub(super) fn draw_fields(
    fb: &mut FrameBuffer,
    x: usize,
    y: usize,
    w: usize,
    rows: usize,
    fields: &[Field],
) -> usize {
    let (columns, cell_w) = grid(w);
    let (mut row, mut column) = (0, 0);
    for (index, field) in fields.iter().enumerate() {
        let span = cell_span(field, columns, cell_w);
        if column + span > columns {
            row += 1;
            column = 0;
        }
        if row >= rows {
            return fields.len() - index;
        }
        draw_field(fb, x + column * cell_w, y + row, span * cell_w, field);
        column += span;
    }
    0
}

pub(super) fn grid_rows(w: usize, fields: &[Field]) -> usize {
    let (columns, cell_w) = grid(w);
    let (mut rows, mut column) = (1, 0);
    for field in fields {
        let span = cell_span(field, columns, cell_w);
        if column + span > columns {
            rows += 1;
            column = 0;
        }
        column += span;
    }
    rows
}
