#![forbid(unsafe_code)]
//! The home view: this machine as a small planet of servers and the gardener who tends them.
//!
//! Drawn after the planet on kennedy.mosoti.dev. It is a still picture of one sample. Nothing
//! moves between samples, so an idle screen costs nothing to keep up.

use super::canvas::Canvas;
use super::framebuffer::FrameBuffer;
use super::models;
use super::motion::Motion;
use super::theme::{self, Rgb};
use super::world::{self, Kind, Meter, Mood, Server, World};
use fabric_core::{AlertSeverity, SERIES_GAP, SnapshotSource};

/// Narrowest slot, in cells, that still fits a server and its label.
const MIN_SLOT: usize = 13;
/// Scenes at least this many pixels tall have a sky worth decorating.
const TALL: i32 = 44;
/// Stars, as shares of the width and of the sky.
const STARS: [(f64, f64); 10] = [
    (0.04, 0.34),
    (0.09, 0.16),
    (0.28, 0.3),
    (0.36, 0.08),
    (0.45, 0.24),
    (0.57, 0.1),
    (0.68, 0.32),
    (0.76, 0.12),
    (0.8, 0.44),
    (0.97, 0.55),
];

const MOON: [&str; 9] = [
    "......ffff......",
    "....ffffffff....",
    "...ffrfffffff.mm",
    "...ffffffffffmm.",
    "...fffffffmmmf..",
    "...fmmmmmmffff..",
    ".mmmffffffrfff..",
    "mm..ffffffff....",
    "......ffff......",
];
const DUCK: [&str; 17] = [
    "......ooooooo......",
    "....oo.......oo....",
    "...o...........o...",
    "..o.......yyy...o..",
    ".o.......yyyyy...o.",
    ".o.......yykyyaa.o.",
    "o........yyyyyaa..o",
    "o..y.....yyyyy....o",
    "o..yy...yyyyy.....o",
    "o..yyyyyyyyyyy....o",
    "o..yyyllyyyyyy....o",
    ".o.yyyylllyyyy...o.",
    ".o..yyyyyyyyy....o.",
    "..o..yyyyyyy....o..",
    "...o...........o...",
    "....oo.......oo....",
    "......ooooooo......",
];
/// The gardener's helmet, eyes open and shut.
const HEAD: [&str; 8] = [
    "...ooooo.......",
    "..ooooooo......",
    ".ooookkkko.....",
    ".oookkgkgk.....",
    ".oookkgkgk.....",
    ".ooookkkko.....",
    "..ooooooo......",
    "...mmmmm.......",
];
const HEAD_ASLEEP: [&str; 8] = [
    "...ooooo.......",
    "..ooooooo......",
    ".ooookkkko.....",
    ".oookkkkkk.....",
    ".oookggkgg.....",
    ".ooookkkko.....",
    "..ooooooo......",
    "...mmmmm.......",
];
const STANDING: [&str; 12] = [
    "..ooooooo......",
    ".ooooooooo.....",
    ".omooooooomm...",
    ".omooooo.mllll.",
    ".omooooo..lmmll",
    ".omooooo..llll.",
    "..mmmmm........",
    "..ooooo........",
    "..oo.oo........",
    "..oo.oo........",
    "..oo.oo........",
    ".mmm.mmm.......",
];
const CHEERING: [&str; 12] = [
    "oo.ooooo.oo....",
    ".ooooooooo.....",
    "..ooooooo......",
    "..ooooooo......",
    "..ooooooo......",
    "..ooooooo......",
    "..mmmmmmm......",
    "..ooooo........",
    "..oo.oo........",
    "..oo.oo........",
    ".mm...mm.......",
    "...............",
];
/// Sitting down, legs out, with the watering can beside it.
const SITTING: [&str; 8] = [
    "..ooooooo......",
    ".ooooooooo.....",
    ".omooooooo.....",
    ".omooooooo.....",
    ".ommmmoooo.....",
    "..ooooooooooo.m",
    "..ooooooooooomm",
    "..mmmmmmmmmmmmm",
];
const SMALL_Z: [&str; 4] = ["mmmm", "..m.", ".m..", "mmmm"];
const BIG_Z: [&str; 5] = ["ooooo", "...o.", "..o..", ".o...", "ooooo"];

/// What moves or is picked, apart from the readings themselves.
#[derive(Default)]
pub struct Stage<'a> {
    pub motion: Option<&'a Motion>,
    /// Index of the picked server.
    pub picked: Option<usize>,
}

pub fn render_planet(fb: &mut FrameBuffer, world: &World, mood: Mood, stage: &Stage<'_>) {
    let (cols, rows) = (fb.cols, fb.rows);
    let panel_h = if rows >= 40 { 11 } else { 8 };
    let scene_h = rows.saturating_sub(panel_h + 3);
    header(fb, world);
    let hidden = scene(fb, world, mood, stage, (1, scene_h));
    let width = cols.saturating_sub(4).min(132);
    let area = ((cols - width) / 2, 1 + scene_h, width, panel_h);
    panel(fb, world, mood, hidden, area);
    let keys = "←→ pick · enter ask about it · / ask anything · space dashboard · q quit";
    let x = (cols.saturating_sub(keys.chars().count())) / 2;
    fb.put_str(
        x,
        rows - 1,
        cols - x,
        keys,
        theme::INK_MUTED,
        theme::GROUND,
        false,
    );
}

pub fn header(fb: &mut FrameBuffer, world: &World) {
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
fn cast(world: &World, picked: Option<usize>, room: usize) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..world.servers.len()).collect();
    order.sort_by_key(|&i| {
        let s = &world.servers[i];
        std::cmp::Reverse((picked == Some(i), s.trouble.as_ref().map(|t| t.severity)))
    });
    order.truncate(room);
    order.sort_unstable();
    let hidden = world.servers.len() - order.len();
    (order, hidden)
}

/// The planet's outline: a hill that peaks in the middle and falls by `sag` at the edges.
struct Ground {
    half: f64,
    peak: i32,
    sag: f64,
}

impl Ground {
    fn at(&self, x: i32) -> i32 {
        let far = (f64::from(x) - self.half) / self.half;
        self.peak + (far * far * self.sag).round() as i32
    }
}

fn scene(
    fb: &mut FrameBuffer,
    world: &World,
    mood: Mood,
    stage: &Stage<'_>,
    (top, rows): (usize, usize),
) -> usize {
    let cols = fb.cols;
    let (cast, hidden) = cast(
        world,
        stage.picked,
        (cols / MIN_SLOT).saturating_sub(1).max(1),
    );
    let (width, height) = (cols as i32, rows as i32 * 2);
    let tall = height >= TALL;
    let sag = (height / 9).min(9) - 1;
    let ground = Ground {
        half: f64::from(width) / 2.0,
        // Two rows of labels go under the lowest point.
        peak: height - sag - 4 - height / 16,
        sag: f64::from(sag),
    };

    let target = world
        .worst()
        .and_then(|t| cast.iter().position(|&i| i == t));
    // The gardener stands beside whoever needs help, and otherwise in the middle of the row.
    let post = target.map_or(cast.len().div_ceil(2), |t| {
        if t < cast.len() / 2 { t + 1 } else { t }
    });
    let slots = cast.len() as i32 + 1;
    let slot_w = width / slots;
    let center = |slot: usize| (2 * slot as i32 + 1) * width / (2 * slots);

    let mut canvas = Canvas::new(cols, rows);
    for (x, y) in STARS {
        let (x, y) = (x * f64::from(width), y * f64::from(ground.peak));
        canvas.set(x as i32, y as i32, Some(theme::LINE));
    }
    if tall {
        canvas.sprite((width / 8, height / 9), &MOON, false);
        canvas.sprite((width - width / 40 - 21, 2), &DUCK, false);
    }
    for x in 0..width {
        let y = ground.at(x);
        canvas.rect((x, y), (1, height - y), theme::GROUND);
        canvas.set(x, y, Some(theme::INK_MUTED));
    }
    let mut placed = Vec::new();
    let model_w = if slot_w < 14 { 11 } else { 13 };
    for (i, &index) in cast.iter().enumerate() {
        let x = center(if i < post { i } else { i + 1 });
        let s = &world.servers[index];
        let phase = match s.kind {
            Kind::Collector => world.beat,
            _ => stage.motion.map_or(0, |m| m.phase(&s.name)),
        };
        models::draw(&mut canvas, (x, ground.at(x)), model_w, tall, s, phase);
        placed.push((x, s, stage.picked == Some(index)));
    }
    let x = center(post);
    gardener(
        &mut canvas,
        (x, ground.at(x)),
        (mood, world.beat),
        target.is_some_and(|t| t < post),
    );
    canvas.paint(fb, top);

    // Everything below the scene is still the planet.
    let below = top + rows;
    fb.fill_rect(0, below, cols, fb.rows - below, theme::GROUND);
    for (x, s, picked) in placed {
        label(
            fb,
            top + ground.at(x) as usize / 2 + 1,
            x as usize,
            slot_w as usize,
            s,
            picked,
        );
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

fn label(fb: &mut FrameBuffer, row: usize, center: usize, slot_w: usize, s: &Server, picked: bool) {
    let room = slot_w.saturating_sub(1);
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
        let x = center.saturating_sub(text.chars().count() / 2);
        let (ink, bg) = if picked && i == 0 {
            (theme::INK_DARK, theme::ACCENT)
        } else {
            (ink, theme::GROUND)
        };
        fb.put_str(x, row + i, room, &text, ink, bg, i == 0);
    }
}

pub fn clip(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(room.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn gardener(
    canvas: &mut Canvas,
    (x, ground): (i32, i32),
    (mood, beat): (Mood, u32),
    faces_left: bool,
) {
    let asleep = mood == Mood::Nap;
    let (head, body): (_, &[&str]) = match mood {
        Mood::Nap => (&HEAD_ASLEEP, &SITTING),
        Mood::Celebrate => (&HEAD, &CHEERING),
        _ => (&HEAD, &STANDING),
    };
    let top = ground - (head.len() + body.len()) as i32;
    // The figure is drawn around its helmet, not around the arm it holds out.
    let left = if faces_left { x - 9 } else { x - 5 };
    canvas.sprite((left, top), head, faces_left);
    canvas.sprite((left, top + head.len() as i32), body, faces_left);
    let way = if faces_left { -1 } else { 1 };
    if asleep {
        // It breathes, and pours, once per sample, when the screen is redrawn anyway.
        let up = (beat / 2 % 2) as i32;
        canvas.sprite((x + 6, top - 4 - up), &SMALL_Z, false);
        canvas.sprite((x + 11, top - 11 - up), &BIG_Z, false);
    }
    if mood == Mood::Help {
        for (dx, dy) in [(10, 12), (11, 14), (10, 16), (11, 18)] {
            canvas.set(
                x + way * dx,
                top + dy + (beat / 2 % 2) as i32,
                Some(theme::WATER),
            );
        }
    }
    if matches!(mood, Mood::Notice | Mood::Dizzy) {
        canvas.rect((x - 1, top - 7), (2, 3), theme::ACCENT);
        canvas.rect((x - 1, top - 3), (2, 1), theme::ACCENT);
    }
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
pub fn strip(fb: &mut FrameBuffer, x: usize, y: usize, w: usize, m: &Meter, bg: Rgb) {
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

pub fn wrap(text: &str, room: usize) -> Vec<String> {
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
            render_planet(&mut fb, &world, mood, &Stage::default());
            let text = text(&fb);
            for expected in ["DEMO DATA", "/models", "98% full", "q quit"] {
                assert!(text.contains(expected), "{cols}x{rows} lacks {expected}");
            }
        }
    }

    #[test]
    fn a_machine_that_cannot_be_read_still_draws() {
        let world = World {
            error: Some("permission denied".into()),
            ..World::default()
        };
        let mut fb = FrameBuffer::new(80, 30);
        render_planet(&mut fb, &world, Gardener::glance(&world), &Stage::default());
        let text = text(&fb);
        assert!(text.contains("permission denied") && text.contains("NO DATA"));
    }
}
