#![forbid(unsafe_code)]
//! Draws a [`FlightDeckView`] on a [`FrameBuffer`]: overview and section detail.

use super::framebuffer::FrameBuffer;
use super::theme::{self, badge_colors, tone_color};
use super::widgets::{LABEL_W, draw_fields, draw_gauge, draw_trend, grid_rows, trends};
use fabric_core::flight_deck::{FlightDeckView, Health, PowerState, Section, TopStrip};

/// Smallest terminal that fits all five rows.
pub const MIN_COLS: usize = 80;
pub const MIN_ROWS: usize = 24;

const TOP_ROWS: usize = 2;
/// Width of the heading column, and the narrowest terminal that gets one.
const RAIL_W: usize = 18;
const RAIL_FROM_COLS: usize = 110;

/// What the viewer is looking at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Focus {
    /// Selected section, `0..=4`.
    pub section: usize,
    /// Whether that section's detail is open.
    pub open: bool,
    /// First detail line on screen.
    pub scroll: usize,
    /// Seconds since the newest sample, when sampling has stalled.
    pub stalled_s: Option<u64>,
}

/// Draws one frame and returns the furthest useful detail scroll offset.
pub fn render(fb: &mut FrameBuffer, view: &FlightDeckView, focus: Focus) -> usize {
    if fb.cols < MIN_COLS || fb.rows < MIN_ROWS {
        let message = format!(
            "This screen is {}x{}. The deck needs {MIN_COLS}x{MIN_ROWS}.",
            fb.cols, fb.rows
        );
        fb.text(0, 0, fb.cols, &message, theme::INK);
        return 0;
    }
    draw_top(fb, &view.top, focus.stalled_s);
    let footer = if focus.open {
        " esc back   1-5 section   j/k scroll   q quit"
    } else {
        " 1-5 open   j/k select   enter detail   q quit"
    };
    fb.text(0, fb.rows - 1, fb.cols, footer, theme::MUTED);
    match view.sections.get(focus.section) {
        Some(section) if focus.open => draw_detail(fb, focus.section, section, focus.scroll),
        _ => {
            draw_overview(fb, view, focus.section);
            0
        }
    }
}

fn draw_badge(fb: &mut FrameBuffer, x: usize, y: usize, health: Health) -> usize {
    let (fg, bg) = badge_colors(health);
    fb.chip(x, y, health.badge(), fg, bg)
}

fn draw_top(fb: &mut FrameBuffer, top: &TopStrip, stalled_s: Option<u64>) {
    let mut x = fb.put(1, 0, 20, &top.host, theme::INK, None, true) + 1;
    let (fg, bg) = match top.state {
        PowerState::Serving => (theme::GOOD, theme::RAISED),
        PowerState::IdleParked => (theme::INK, theme::RAISED),
        PowerState::VramHeld | PowerState::Unknown => (theme::ON_ACCENT, theme::ACCENT),
    };
    x = fb.chip(x, 0, top.state.label(), fg, Some(bg)) + 1;
    if top.demo {
        x = fb.chip(x, 0, "DEMO MODE", theme::ON_ACCENT, Some(theme::ACCENT)) + 1;
    }
    if let Some(seconds) = stalled_s {
        let text = format!("STALE {seconds}s");
        x = fb.chip(x, 0, &text, theme::ON_ACCENT, Some(theme::BAD)) + 1;
    }
    let room = fb.cols.saturating_sub(x + 1);
    let width = top.power.chars().count().min(room);
    fb.put(
        fb.cols - 1 - width,
        0,
        room,
        &top.power,
        theme::INK,
        None,
        true,
    );

    let mut x = 1;
    for field in &top.readings {
        x = fb.text(x, 1, LABEL_W, &field.label, theme::MUTED) + 1;
        let room = fb.cols.saturating_sub(x);
        x = fb.text(x, 1, room, &field.value, tone_color(field.tone)) + 2;
    }
}

fn draw_overview(fb: &mut FrameBuffer, view: &FlightDeckView, selected: usize) {
    let room = fb.rows - TOP_ROWS - 1;
    let height = room / view.sections.len().max(1);
    for (index, section) in view.sections.iter().enumerate() {
        let y = TOP_ROWS + index * height;
        if fb.cols >= RAIL_FROM_COLS {
            draw_wide(fb, index, section, y, height, index == selected);
        } else {
            draw_narrow(fb, index, section, y, height, index == selected);
        }
    }
}

fn draw_title(fb: &mut FrameBuffer, index: usize, title: &str, y: usize, selected: bool) -> usize {
    let color = if selected { theme::ACCENT } else { theme::INK };
    let marker = if selected { "›" } else { " " };
    fb.text(0, y, 1, marker, theme::ACCENT);
    let text = format!("[{}] {title}", index + 1);
    fb.put(1, y, fb.cols - 1, &text, color, None, true)
}

fn hidden_note(hidden: usize) -> Option<String> {
    (hidden > 0).then(|| format!("+{hidden} more"))
}

/// Heading in a left rail, content beside it, under a hairline.
fn draw_wide(
    fb: &mut FrameBuffer,
    index: usize,
    section: &Section,
    y: usize,
    height: usize,
    selected: bool,
) {
    fb.rule(1, y, fb.cols - 2);
    draw_title(fb, index, section.title, y + 1, selected);
    draw_badge(fb, 4, y + 2, section.health);
    let w = fb.cols - RAIL_W - 1;
    fb.text(RAIL_W, y + 1, w, &section.headline, headline_color(section));
    let mut row = y + 2;
    if let Some(gauge) = &section.gauge {
        draw_gauge(fb, RAIL_W, row, w, gauge);
        row += 1;
    }
    let hidden = draw_fields(fb, RAIL_W, row, w, y + height - row, &section.fields);
    if let Some(note) = hidden_note(hidden) {
        fb.text(5, y + 3, RAIL_W - 5, &note, theme::MUTED);
    }
    let spare = row + grid_rows(w, &section.fields)..y + height;
    for (y, trend) in spare.zip(trends(section)) {
        draw_trend(fb, RAIL_W, y, w, trend);
    }
}

/// Heading, headline and badge share one line.
fn draw_narrow(
    fb: &mut FrameBuffer,
    index: usize,
    section: &Section,
    y: usize,
    height: usize,
    selected: bool,
) {
    let w = fb.cols - 5;
    let mut row = y + 1;
    if let Some(gauge) = &section.gauge {
        draw_gauge(fb, 5, row, w, gauge);
        row += 1;
    }
    let hidden = draw_fields(fb, 5, row, w, y + height - row, &section.fields);

    let x = draw_title(fb, index, section.title, y, selected) + 2;
    let right = fb.cols - (section.health.badge().len() + 2);
    draw_badge(fb, right, y, section.health);
    // The count is dropped before a warning is cut short.
    let note = hidden_note(hidden)
        .filter(|note| x + section.headline.chars().count() + note.len() + 2 <= right);
    let end = note.as_ref().map_or(right, |note| right - note.len() - 1);
    if let Some(note) = &note {
        fb.text(end, y, note.len(), note, theme::MUTED);
    }
    fb.text(x, y, end - x, &section.headline, headline_color(section));
}

const fn headline_color(section: &Section) -> theme::Rgb {
    match section.health {
        Health::Warn => theme::ACCENT,
        Health::Crit => theme::BAD,
        Health::Ok | Health::Idle | Health::NoData => theme::INK,
    }
}

fn draw_detail(fb: &mut FrameBuffer, index: usize, section: &Section, scroll: usize) -> usize {
    let w = fb.cols - 4;
    fb.rule(1, TOP_ROWS, fb.cols - 2);
    let x = draw_title(fb, index, section.title, TOP_ROWS + 1, true) + 1;
    let x = draw_badge(fb, x, TOP_ROWS + 1, section.health) + 1;
    fb.text(
        x,
        TOP_ROWS + 1,
        fb.cols - x,
        &section.headline,
        headline_color(section),
    );

    // Lay the body out on a sheet as tall as it needs, then copy a window of it.
    let groups = || section.detail.iter().filter(|g| !g.fields.is_empty());
    let height = section.notes.len()
        + usize::from(section.gauge.is_some())
        + trends(section).count()
        + grid_rows(w, &section.fields)
        + 1
        + groups().map(|g| 2 + grid_rows(w, &g.fields)).sum::<usize>();
    let mut sheet = FrameBuffer::new(fb.cols, height);
    let mut y = 0;
    for note in &section.notes {
        sheet.text(2, y, w, note, theme::ACCENT);
        y += 1;
    }
    if let Some(gauge) = &section.gauge {
        draw_gauge(&mut sheet, 2, y, w, gauge);
        y += 1;
    }
    for trend in trends(section) {
        draw_trend(&mut sheet, 2, y, w, trend);
        y += 1;
    }
    draw_fields(&mut sheet, 2, y, w, usize::MAX, &section.fields);
    y += grid_rows(w, &section.fields) + 1;
    for group in groups() {
        sheet.put(2, y, w, &group.title, theme::INK, None, true);
        draw_fields(&mut sheet, 2, y + 1, w, usize::MAX, &group.fields);
        y += 2 + grid_rows(w, &group.fields);
    }

    let top = TOP_ROWS + 2;
    let room = fb.rows - top - 1;
    let last = height.saturating_sub(room + 1);
    let scroll = scroll.min(last);
    let shown = room.min(height - scroll);
    let from = scroll * fb.cols;
    let to = top * fb.cols;
    fb.cells[to..to + shown * fb.cols].copy_from_slice(&sheet.cells[from..from + shown * fb.cols]);
    if last > 0 {
        let text = format!("line {} of {height}", scroll + 1);
        let x = fb.cols - text.len() - 1;
        fb.text(x, fb.rows - 1, text.len(), &text, theme::MUTED);
    }
    last
}
