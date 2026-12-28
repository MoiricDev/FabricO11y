#![forbid(unsafe_code)]
//! The home view: this machine as a small planet of servers and the gardener who tends them.
//!
//! Drawn after the planet on kennedy.mosoti.dev. It is a still picture of one sample. Nothing
//! moves between samples, so an idle screen costs nothing to keep up.

use super::canvas::{Canvas, DOTS, Place, Point, ellipse};
use super::framebuffer::FrameBuffer;
use super::theme::{self, Rgb};
use super::world::{self, Meter, Mood, Server, World};
use fabric_core::{AlertSeverity, SERIES_GAP, SnapshotSource};

/// Narrowest slot, in cells, that still fits a server and its label.
const MIN_SLOT: usize = 12;
/// Server bodies, width by height, in dots at full size.
const BODIES: [(f64, f64); 5] = [
    (24.0, 32.0),
    (20.0, 46.0),
    (26.0, 38.0),
    (20.0, 52.0),
    (24.0, 28.0),
];
/// Stars, as shares of the width and of the sky.
const STARS: [(f64, f64); 9] = [
    (0.05, 0.55),
    (0.13, 0.12),
    (0.27, 0.42),
    (0.36, 0.08),
    (0.44, 0.3),
    (0.58, 0.1),
    (0.67, 0.38),
    (0.77, 0.16),
    (0.95, 0.62),
];

pub fn render_planet(fb: &mut FrameBuffer, world: &World, mood: Mood) {
    let (cols, rows) = (fb.cols, fb.rows);
    let panel_h = if rows >= 40 { 11 } else { 8 };
    let scene_h = rows.saturating_sub(panel_h + 3);
    header(fb, world);
    let hidden = scene(fb, world, mood, 1, scene_h);
    let width = cols.saturating_sub(4).min(132);
    let area = ((cols - width) / 2, 1 + scene_h, width, panel_h);
    panel(fb, world, mood, hidden, area);
    let keys = "[enter] look closer   [0] every panel   [1-5] by area   [h] host   [q] quit";
    let x = (cols.saturating_sub(keys.chars().count())) / 2;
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

fn header(fb: &mut FrameBuffer, world: &World) {
    let bg = theme::BG_CANVAS;
    fb.put_str(2, 0, 6, "Fabric", theme::INK_PRIMARY, bg, true);
    fb.put_str(10, 0, 30, &world.hostname, theme::INK_MUTED, bg, false);
    let pill = format!(" {} ", world.source.label());
    let right = format!("{}  ", world.clock);
    let x = fb
        .cols
        .saturating_sub(pill.chars().count() + right.chars().count() + 1);
    let (fg, fill) = if world.source == SnapshotSource::Daemon {
        (theme::ACCENT_OK, theme::BG_HERO)
    } else {
        (theme::INK_DARK, theme::ACCENT)
    };
    fb.put_str(x, 0, 40, &pill, fg, fill, true);
    let x = x + pill.chars().count() + 1;
    fb.put_str(x, 0, 12, &right, theme::INK_MUTED, bg, false);
}

/// Picks who fits, troubled servers first, keeping the usual order. Returns who was left out too.
fn cast(world: &World, room: usize) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..world.servers.len()).collect();
    order.sort_by_key(|&i| {
        let s = &world.servers[i];
        std::cmp::Reverse(s.trouble.as_ref().map(|t| t.severity))
    });
    order.truncate(room);
    order.sort_unstable();
    let hidden = world.servers.len() - order.len();
    (order, hidden)
}

fn scene(fb: &mut FrameBuffer, world: &World, mood: Mood, top: usize, rows: usize) -> usize {
    let cols = fb.cols;
    let (cast, hidden) = cast(world, (cols / MIN_SLOT).saturating_sub(1).max(1));
    let (w, h) = ((cols * DOTS.0) as f64, (rows * DOTS.1) as f64);
    let target = world
        .worst()
        .and_then(|t| cast.iter().position(|&i| i == t));
    // The gardener stands beside whoever needs help, and otherwise in the middle of the row.
    let post = target.map_or(cast.len().div_ceil(2), |t| {
        if t < cast.len() / 2 { t + 1 } else { t }
    });
    let slots = cast.len() + 1;
    // Outer servers lean away from the middle, so the row stops short of the edges.
    let margin = w * 0.04;
    let slot_w = (w - margin * 2.0) / slots as f64;
    let peak = h * 0.66;
    let sag = h * 0.17;
    let radius = ((w / 2.0).powi(2) + sag * sag) / (2.0 * sag);
    let core = (w / 2.0, peak + radius);
    let scale = (h / 124.0).clamp(0.55, 1.25).min(slot_w / 26.0);
    let place = |slot: usize| {
        let turn = ((margin + (slot as f64 + 0.5) * slot_w - w / 2.0) / radius).asin();
        Place {
            origin: (core.0 + turn.sin() * radius, core.1 - turn.cos() * radius),
            turn,
            scale,
        }
    };

    for (x, y) in STARS {
        let (x, y) = ((x * cols as f64) as usize, (y * rows as f64 * 0.5) as usize);
        fb.set(x, top + y, '+', theme::LINE, theme::BG_CANVAS, false);
    }
    let mut canvas = Canvas::new(cols, rows);
    let ground: Vec<Point> = (0..=cols)
        .map(|c| {
            let x = (c * DOTS.0) as f64;
            (x, core.1 - (radius.powi(2) - (x - core.0).powi(2)).sqrt())
        })
        .collect();
    canvas.line(&ground, theme::INK_PRIMARY);
    if rows >= 24 {
        moon(&mut canvas, (w * 0.16, h * 0.17), scale);
    }
    let duck_scale = if rows >= 24 { scale * 0.9 } else { scale * 0.7 };
    duck(&mut canvas, (w * 0.88, 21.0 * duck_scale + 1.0), duck_scale);

    let mut slot = 0;
    let mut signs = Vec::new();
    for (i, &index) in cast.iter().enumerate() {
        if slot == post {
            slot += 1;
        }
        let at = place(slot);
        let s = &world.servers[index];
        let (bw, bh) = BODIES[i % BODIES.len()];
        server(&mut canvas, at, (bw, bh), s);
        if let Some(t) = &s.trouble {
            signs.push((at.at((0.0, bh + 6.0)), severity_color(t.severity)));
        }
        label(fb, top, at.origin, slot_w, s);
        slot += 1;
    }
    let at = place(post);
    gardener(&mut canvas, at, mood, target.is_some_and(|t| t < post));
    canvas.paint(fb, top, theme::BG_CANVAS);

    // Letters stay upright and sit on top of the drawing.
    let cell = |(x, y): Point| {
        (
            (x / 2.0).max(0.0) as usize,
            top + (y / 4.0).max(0.0) as usize,
        )
    };
    for (p, color) in signs {
        let (x, y) = cell(p);
        fb.put_str(
            x.saturating_sub(1),
            y,
            3,
            " ! ",
            theme::INK_DARK,
            color,
            true,
        );
    }
    match mood {
        Mood::Nap => {
            for (i, z) in ['z', 'z', 'Z'].into_iter().enumerate() {
                let (x, y) = cell(at.at((11.0 + i as f64 * 5.0, 50.0 + i as f64 * 5.0)));
                let ink = [theme::INK_PRIMARY, theme::INK_MUTED, theme::LINE][i];
                fb.set(x, y, z, ink, theme::BG_CANVAS, true);
            }
        }
        Mood::Notice | Mood::Dizzy => {
            let (x, y) = cell(at.at((0.0, 54.0)));
            let sign = if mood == Mood::Notice { '!' } else { '?' };
            fb.set(x, y, sign, theme::ACCENT, theme::BG_CANVAS, true);
        }
        _ => {}
    }
    hidden
}

fn severity_color(severity: AlertSeverity) -> Rgb {
    if severity == AlertSeverity::Page {
        theme::ACCENT_PAGE
    } else {
        theme::ACCENT
    }
}

fn label(fb: &mut FrameBuffer, top: usize, ground: Point, slot_w: f64, s: &Server) {
    let room = (slot_w as usize / DOTS.0).saturating_sub(1);
    let row = top + (ground.1 / 4.0) as usize + 2;
    let value = match &s.trouble {
        Some(t) => severity_color(t.severity),
        None if s.asleep => theme::LINE,
        None => theme::INK_MUTED,
    };
    for (i, (text, ink)) in [(&s.name, theme::INK_PRIMARY), (&s.value, value)]
        .into_iter()
        .enumerate()
    {
        let text = clip(text, room);
        let x = ((ground.0 / 2.0) as usize).saturating_sub(text.chars().count() / 2);
        fb.put_str(x, row + i, room, &text, ink, theme::BG_CANVAS, i == 0);
    }
}

fn clip(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(room.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn rect(at: Place, x: f64, y: f64, w: f64, h: f64) -> [Point; 4] {
    [
        at.at((x, y)),
        at.at((x + w, y)),
        at.at((x + w, y + h)),
        at.at((x, y + h)),
    ]
}

/// A server standing on the ground. The lamps are a gauge: they fill from the bottom.
fn server(canvas: &mut Canvas, at: Place, (w, h): (f64, f64), s: &Server) {
    let ink = if s.asleep {
        theme::LINE
    } else {
        theme::INK_PRIMARY
    };
    canvas.shape(&rect(at, -w / 2.0, 0.0, w, h), ink);
    let shelves: Vec<f64> = (0..)
        .map(|i| 4.0 + f64::from(i) * 5.0)
        .take_while(|y| *y < h - 15.0)
        .collect();
    let lit = match s.load {
        _ if s.asleep => 0,
        None => shelves.len(),
        Some(load) => (usize::from(load) * shelves.len()).div_ceil(100).max(1),
    };
    let lamp = s
        .trouble
        .as_ref()
        .map_or(theme::ACCENT_OK, |t| severity_color(t.severity));
    for (i, &y) in shelves.iter().enumerate() {
        canvas.line(
            &[at.at((-w / 2.0 + 4.0, y)), at.at((w / 2.0 - 9.0, y))],
            if s.asleep { theme::FILL } else { theme::LINE },
        );
        let color = if i < lit { lamp } else { theme::FILL };
        canvas.block(at.at((w / 2.0 - 5.0, y)), (2, 2), color);
    }
    let eyes = h - 7.0;
    for side in [-4.0, 4.0] {
        if s.asleep {
            canvas.line(&[at.at((side - 1.5, eyes)), at.at((side + 1.5, eyes))], ink);
        } else {
            canvas.block(at.at((side, eyes)), (2, 2), ink);
        }
    }
    let mouth = h - 11.0;
    let bend = match (&s.trouble, s.asleep) {
        (Some(_), _) => 2.5,
        (None, true) => 0.0,
        (None, false) => -2.5,
    };
    canvas.line(
        &[
            at.at((-4.5, mouth)),
            at.at((-2.0, mouth + bend)),
            at.at((2.0, mouth + bend)),
            at.at((4.5, mouth)),
        ],
        ink,
    );
}

fn gardener(canvas: &mut Canvas, at: Place, mood: Mood, faces_left: bool) {
    let ink = theme::INK_PRIMARY;
    let way = if faces_left { -1.0 } else { 1.0 };
    let lift = if mood == Mood::Celebrate { 6.0 } else { 0.0 };
    let at = Place {
        origin: at.at((0.0, lift)),
        turn: at.turn + if mood == Mood::Nap { 0.1 } else { 0.0 },
        ..at
    };
    for side in [-4.0, 4.0] {
        canvas.shape(&rect(at, side - 2.0, 0.0, 4.0, 10.0), ink);
    }
    canvas.shape(&rect(at, -9.0, 9.0, 18.0, 16.0), ink);
    canvas.shape(
        &ellipse(at.at((0.0, 34.0)), 10.0 * at.scale, 10.0 * at.scale),
        ink,
    );
    let visor = rect(at, if faces_left { -8.0 } else { -3.0 }, 31.0, 11.0, 7.0);
    canvas.line(&[visor[0], visor[1], visor[2], visor[3], visor[0]], ink);
    let eye = way * 2.5;
    if mood == Mood::Nap {
        canvas.line(&[at.at((eye - 2.5, 34.0)), at.at((eye + 2.5, 34.0))], ink);
    } else {
        canvas.block(at.at((eye, 34.5)), (2, 2), ink);
    }
    let reach = match mood {
        Mood::Celebrate => 34.0,
        Mood::Notice => 26.0,
        Mood::Help => 21.0,
        _ => 16.0,
    };
    let hand = (way * 17.0, reach);
    canvas.line(&[at.at((way * 9.0, 21.0)), at.at(hand)], ink);
    canvas.line(
        &[at.at((way * 9.0, 18.0)), at.at((hand.0, reach - 3.0))],
        ink,
    );
    // The watering can, spout first.
    let can = rect(at, hand.0 - 3.0, reach - 9.0, 7.0, 7.0);
    canvas.shape(&can, theme::INK_MUTED);
    let spout = [
        at.at((way * 20.0, reach - 6.0)),
        at.at((way * 25.0, reach - 1.0)),
    ];
    canvas.line(&spout, theme::INK_MUTED);
    if mood == Mood::Help {
        for i in 0..3 {
            let (x, y) = (
                way * (26.0 + f64::from(i)),
                reach - 4.0 - f64::from(i) * 5.0,
            );
            canvas.line(&[at.at((x, y)), at.at((x, y - 2.0))], theme::ACCENT_OK);
        }
    }
}

fn moon(canvas: &mut Canvas, c: Point, scale: f64) {
    let r = 11.0 * scale;
    let ring: Vec<Point> = ellipse((0.0, 0.0), 23.0 * scale, 6.0 * scale)
        .into_iter()
        .map(|(x, y)| (c.0 + x, c.1 + y - x * 0.25))
        .collect();
    canvas.shape(&ring, theme::INK_MUTED);
    canvas.fill(&ellipse(c, r, r), None);
    canvas.fill(&ellipse(c, r - 1.0, r - 1.0), Some(theme::FILL));
    // The near half of the ring passes in front.
    canvas.line(&ring[1..18], theme::INK_MUTED);
}

/// The rubber duck, in its helmet. It gives advice.
fn duck(canvas: &mut Canvas, c: Point, scale: f64) {
    let at = |x: f64, y: f64| (c.0 + x * scale, c.1 + y * scale);
    let r = 21.0 * scale;
    let helmet = ellipse(c, r, r);
    canvas.shape(&helmet, theme::INK_PRIMARY);
    canvas.fill(
        &[at(-14.0, 0.0), at(-5.0, 4.0), at(-9.0, 10.0)],
        Some(theme::DUCK),
    );
    canvas.fill(
        &ellipse(at(-2.0, 8.0), 11.0 * scale, 6.0 * scale),
        Some(theme::DUCK),
    );
    canvas.fill(
        &ellipse(at(4.0, -4.0), 7.0 * scale, 7.0 * scale),
        Some(theme::DUCK),
    );
    canvas.fill(
        &[at(11.0, -6.0), at(17.0, -4.0), at(11.0, -1.0)],
        Some(theme::INK_MUTED),
    );
    canvas.fill(&ellipse(at(6.0, -5.0), 1.2, 1.2), None);
}

fn panel(
    fb: &mut FrameBuffer,
    world: &World,
    mood: Mood,
    hidden: usize,
    (x, y, w, h): (usize, usize, usize, usize),
) {
    let bg = theme::BG_PANEL;
    fb.draw_box(x, y, w, h, "", theme::BORDER_SUBTLE, theme::INK_PRIMARY, bg);
    let meters = w >= 110 && h >= 11 && !world.meters.is_empty();
    let left = x + 3;
    let room = if meters { w - 50 } else { w - 6 };
    let title = "What the gardener is thinking";
    fb.put_str(left, y + 1, room, title, theme::INK_PRIMARY, bg, true);

    let tall = h >= 11;
    let chips = y + if tall { 3 } else { 2 };
    let mut at = left;
    for m in Mood::ALL {
        let chip = format!(" {} ", m.label());
        let (fg, fill) = if m == mood {
            (theme::INK_DARK, theme::ACCENT)
        } else {
            (theme::INK_MUTED, theme::BG_HERO)
        };
        fb.put_str(at, chips, chip.len(), &chip, fg, fill, m == mood);
        at += chip.len() + if m == Mood::Celebrate { 3 } else { 1 };
    }

    let mut row = chips + if tall { 2 } else { 1 };
    for line in wrap(&world::thought(mood, world), room).iter().take(2) {
        fb.put_str(left, row, room, line, theme::INK_PRIMARY, bg, false);
        row += 1;
    }
    if let Some(command) = world::advice(world) {
        let says = "The duck says try ";
        fb.put_str(left, row, room, says, theme::INK_MUTED, bg, false);
        let room = room.saturating_sub(says.len());
        fb.put_str(
            left + says.len(),
            row,
            room,
            &command,
            theme::ACCENT,
            bg,
            true,
        );
    }
    let awake = world.servers.iter().filter(|s| !s.asleep).count();
    let mut notes = vec![format!("{awake} of {} reporting", world.servers.len())];
    if hidden > 0 {
        notes.push(format!("{hidden} more off screen"));
    }
    notes.push(world.footprint.clone());
    fb.put_str(
        left,
        y + h - 2,
        room,
        &notes.join(" · "),
        theme::INK_MUTED,
        bg,
        false,
    );

    if meters {
        let left = x + w - 44;
        fb.put_str(
            left,
            y + 1,
            40,
            "Last 15 minutes",
            theme::INK_PRIMARY,
            bg,
            true,
        );
        for (i, m) in world.meters.iter().take(3).enumerate() {
            let row = y + 3 + i * 2;
            fb.put_str(left, row, 9, m.label, theme::INK_MUTED, bg, false);
            strip(fb, left + 9, row, 24, m, bg);
            fb.put_str(left + 35, row, 7, &m.now, theme::INK_PRIMARY, bg, true);
        }
    }
}

/// A one-line history on the meter's own fixed scale, so small changes look small.
fn strip(fb: &mut FrameBuffer, x: usize, y: usize, w: usize, m: &Meter, bg: Rgb) {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    for col in 0..w {
        let from = col * m.series.len() / w;
        let to = ((col + 1) * m.series.len() / w).max(from + 1);
        let peak = m
            .series
            .get(from..to.min(m.series.len()))
            .into_iter()
            .flatten()
            .filter(|v| **v != SERIES_GAP)
            .max();
        let (ch, ink) = match peak {
            None => ('·', theme::FILL),
            Some(v) => {
                let level = u128::from(*v) * 7 / u128::from(m.full.max(1));
                (BARS[(level as usize).min(7)], theme::ACCENT_OK)
            }
        };
        fb.set(x + col, y, ch, ink, bg, false);
    }
}

fn wrap(text: &str, room: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().expect("starts with one line");
        if line.is_empty() {
            line.push_str(word);
        } else if line.chars().count() + 1 + word.chars().count() <= room {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(word.to_owned());
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::live::TuiSource;
    use crate::tui::world::Gardener;

    fn text(fb: &FrameBuffer) -> String {
        fb.cells
            .chunks(fb.cols)
            .map(|row| row.iter().map(|c| c.ch).collect::<String>() + "\n")
            .collect()
    }

    #[test]
    fn trouble_stays_on_screen_at_every_size() {
        let world = TuiSource::Demo.load_world();
        let mood = Gardener::glance(&world);
        for (cols, rows) in [(80, 24), (80, 30), (100, 39), (160, 45), (240, 120)] {
            let mut fb = FrameBuffer::new(cols, rows);
            render_planet(&mut fb, &world, mood);
            let text = text(&fb);
            for expected in ["DEMO DATA", "/models", "98% full", " ! ", "[q] quit"] {
                assert!(text.contains(expected), "{cols}x{rows} lacks {expected}");
            }
        }
    }

    #[test]
    fn a_machine_that_cannot_be_read_still_draws() {
        let world = World {
            source: SnapshotSource::Unavailable,
            hostname: String::new(),
            clock: String::new(),
            servers: Vec::new(),
            meters: Vec::new(),
            footprint: "collector off".into(),
            error: Some("permission denied".into()),
        };
        let mut fb = FrameBuffer::new(80, 30);
        render_planet(&mut fb, &world, Gardener::glance(&world));
        let text = text(&fb);
        assert!(text.contains("permission denied") && text.contains("NO DATA"));
    }
}
