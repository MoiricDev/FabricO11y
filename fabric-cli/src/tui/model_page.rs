#![forbid(unsafe_code)]
//! The page of a running model, drawn from whatever facets its runtime describes.
//!
//! Every decision about what goes where, how big, and how fast is made by [`Physics`]. This file
//! only knows how to draw each [`Instrument`] in terminal pixels.

use super::canvas::Canvas;
use super::framebuffer::FrameBuffer;
use super::planet::{clip, header};
use super::theme::{self, Rgb};
use super::world::World;
use fabric_core::facet::{FacetSet, Instrument, Physics, Placed, Rect, Viewport};
use std::f64::consts::TAU;

const BG: Rgb = theme::BG_PANEL;
/// Rows above the instruments: the top bar, the headline, and the line under it.
const TOP: usize = 5;
/// Rows below them.
const BOTTOM: usize = 2;

/// Every model that describes itself, and the one on screen.
#[derive(Default)]
pub struct Models {
    all: Vec<Physics>,
    shown: usize,
    silent: bool,
    now_ms: i64,
}

impl Models {
    pub fn observe(&mut self, sets: Vec<FacetSet>, now_ms: i64) {
        let name = self.current().map(|p| p.set().model.clone());
        let mut before = std::mem::take(&mut self.all);
        for set in sets {
            let known = before.iter().position(|p| p.set().model == set.model);
            self.all.push(match known {
                Some(i) => {
                    let mut physics = before.swap_remove(i);
                    physics.observe(set);
                    physics
                }
                None => Physics::new(set),
            });
        }
        self.shown = self
            .all
            .iter()
            .position(|p| Some(&p.set().model) == name.as_ref())
            .unwrap_or(0);
        self.now_ms = now_ms;
        self.silent = self.current().is_some_and(|p| p.set().is_silent(now_ms));
    }

    fn current(&self) -> Option<&Physics> {
        self.all.get(self.shown)
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn turn(&mut self, forward: bool) {
        let count = self.all.len().max(1);
        self.shown = (self.shown + if forward { 1 } else { count - 1 }) % count;
        self.silent = self
            .current()
            .is_some_and(|p| p.set().is_silent(self.now_ms));
    }

    pub fn show(&mut self, model: &str) {
        if let Some(i) = self.all.iter().position(|p| p.set().model == model) {
            self.shown = i;
        }
    }

    /// Moves the model on screen. A silent one stays as it was. Returns whether anything changed.
    pub fn step(&mut self, dt: f64) -> bool {
        !self.silent && self.all.get_mut(self.shown).is_some_and(|p| p.step(dt))
    }
}

/// Sizes in cells. A tile holds its label, its instrument, and a line of context.
fn viewport(cols: usize, rows: usize) -> Viewport {
    Viewport {
        width: cols.saturating_sub(4) as f64,
        height: rows.saturating_sub(TOP + BOTTOM) as f64,
        min_tile: (23.0, 5.0),
        gap: 1.0,
    }
}

pub fn render_model(fb: &mut FrameBuffer, world: &World, models: &Models) {
    header(fb, world);
    let (cols, rows) = (fb.cols, fb.rows);
    let back = theme::BG_CANVAS;
    let mut keys = "/ ask · space host charts · esc planet · p hold still · q quit".to_owned();
    let scene = models.current().and_then(|p| p.scene(viewport(cols, rows)));
    if let Some(scene) = scene {
        let (headline, detail) = if models.silent {
            let set = models.current().map_or(0, |p| p.set().at_ms);
            let seconds = (models.now_ms - set) / 1_000;
            let age = if seconds < 120 {
                format!("{seconds} seconds")
            } else {
                format!("{} minutes", seconds / 60)
            };
            (
                format!("{} went quiet {age} ago", scene.model),
                "These are its last readings.".to_owned(),
            )
        } else {
            (scene.headline.clone(), scene.detail.clone())
        };
        let warm = scene
            .tiles
            .iter()
            .chain([&scene.core])
            .any(|t| t.heat >= 0.5);
        let ink = if models.silent {
            theme::INK_MUTED
        } else if warm {
            theme::ACCENT_PAGE
        } else {
            theme::INK_PRIMARY
        };
        fb.put_str(3, 2, cols - 6, &clip(&headline, cols - 6), ink, back, true);
        let detail = clip(&detail, cols - 6);
        fb.put_str(3, 3, cols - 6, &detail, theme::INK_MUTED, back, false);

        let mut canvas = Canvas::new(cols, rows);
        let core = cells(scene.core.rect);
        draw_core(&mut canvas, core, &scene.core, models.silent);
        for tile in &scene.tiles {
            draw_tile(&mut canvas, cells(tile.rect), tile, models.silent);
        }
        canvas.paint(fb, 0);
        label_core(fb, core, &scene.core);
        for tile in &scene.tiles {
            label_tile(fb, cells(tile.rect), tile);
        }
        if models.all.len() > 1 {
            keys = format!(
                "←→ model {} of {} · {keys}",
                models.shown + 1,
                models.all.len()
            );
        }
        if !scene.hidden.is_empty() {
            keys = format!("{} more on a taller screen · {keys}", scene.hidden.len());
        }
    } else {
        let lines = [
            ("No model has described itself yet.", theme::INK_PRIMARY),
            (
                "A runtime appears here once it sends its facets:",
                theme::INK_MUTED,
            ),
            (
                "fabric facets example | fabric facets feed",
                theme::ACCENT_OK,
            ),
        ];
        for (i, (text, ink)) in lines.into_iter().enumerate() {
            let x = (cols.saturating_sub(text.chars().count())) / 2;
            fb.put_str(x, rows / 2 - 2 + i * 2, cols - x, text, ink, back, i == 0);
        }
    }
    let keys = clip(&keys, cols - 2);
    let x = (cols - keys.chars().count()) / 2;
    fb.put_str(x, rows - 1, cols - x, &keys, theme::INK_MUTED, back, false);
}

/// Whole cells on screen. Rounding both edges keeps neighbors apart.
#[derive(Clone, Copy)]
struct Cells {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

fn cells(r: Rect) -> Cells {
    let edge = |v: f64| v.round().max(0.0) as usize;
    let (x, y) = (edge(r.x), edge(r.y));
    Cells {
        x: x + 2,
        y: y + TOP,
        w: edge(r.x + r.w) - x,
        h: edge(r.y + r.h) - y,
    }
}

/// Gold while all is well, turning red as it needs a look.
fn tone(heat: f64, silent: bool) -> Rgb {
    if silent {
        return theme::LINE;
    }
    theme::ACCENT.mix(theme::ACCENT_PAGE, (heat - 0.3) / 0.3)
}

/// Whether the label needs the whole top row, which moves the value to the bottom one.
fn tight(c: Cells, t: &Placed) -> bool {
    t.label.chars().count() + t.text.chars().count() + 5 > c.w
}

fn label_tile(fb: &mut FrameBuffer, c: Cells, t: &Placed) {
    let room = c.w.saturating_sub(4);
    let value = clip(&t.text, room);
    let at = c.x + c.w - 2 - value.chars().count();
    let tight = tight(c, t);
    let label = clip(&t.label, room);
    fb.put_str(c.x + 2, c.y, room, &label, theme::INK_MUTED, BG, false);
    let ink = if t.heat >= 0.5 {
        theme::ACCENT_PAGE
    } else {
        theme::INK_PRIMARY
    };
    let row = if tight { c.y + c.h - 1 } else { c.y };
    fb.put_str(at, row, room, &value, ink, BG, true);
    if c.h >= 6
        && !tight
        && let Some(usual) = &t.usual_text
    {
        let text = clip(&format!("usually {usual}"), room);
        fb.put_str(c.x + 2, c.y + c.h - 1, room, &text, theme::LINE, BG, false);
    }
}

fn draw_tile(canvas: &mut Canvas, c: Cells, t: &Placed, silent: bool) {
    let color = tone(t.heat, silent);
    let (left, top) = (c.x as i32, c.y as i32 * 2);
    canvas.rect((left, top), (c.w as i32, c.h as i32 * 2), BG);
    if t.heat >= 0.5 {
        canvas.rect((left, top), (1, c.h as i32 * 2), color);
    }
    let caption = i32::from(c.h >= 6 || tight(c, t));
    let area = Area {
        x: left + 2,
        y: top + 3,
        w: (c.w as i32 - 4).max(1),
        h: (c.h as i32 * 2 - 4 - caption * 2).max(1),
    };
    match t.instrument {
        Instrument::Level => level(canvas, area, t, color),
        Instrument::Slots => slots(canvas, area, t, color),
        Instrument::Queue => queue(canvas, area, t, color),
        Instrument::Beat => beat(canvas, area, t, color),
        Instrument::Trace | Instrument::Core => trace(canvas, area, t, color),
    }
}

/// Pixels an instrument may use.
#[derive(Clone, Copy)]
struct Area {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

/// How near two places in a cycle are, 1 for the same place and 0 from `reach` away.
fn near(a: f64, b: f64, reach: f64) -> f64 {
    let gap = (a - b).rem_euclid(1.0);
    (1.0 - gap.min(1.0 - gap) / reach).max(0.0)
}

fn level(canvas: &mut Canvas, a: Area, t: &Placed, color: Rgb) {
    let h = (a.h / 2).clamp(2, 8);
    let y = a.y + (a.h - h) / 2;
    let filled = t.fraction.unwrap_or(0.0) * f64::from(a.w);
    for dx in 0..a.w {
        // The edge pixel is partly lit, so the level creeps instead of jumping.
        let lit = (filled - f64::from(dx)).clamp(0.0, 1.0);
        let shine = if filled > 0.0 {
            near(f64::from(dx) / filled.max(1.0), t.phase, 0.18) * 0.45
        } else {
            0.0
        };
        let ink = theme::FILL.mix(color.mix(theme::INK_PRIMARY, shine), lit);
        canvas.rect((a.x + dx, y), (1, h), ink);
    }
}

fn slots(canvas: &mut Canvas, a: Area, t: &Placed, color: Rgb) {
    let share = t.fraction.unwrap_or(0.0);
    // The limit is not drawn data, so it is worked back from the share when there is one.
    let count = if share > 0.0 {
        (t.value / share).round() as i32
    } else {
        t.recent.len().clamp(1, 8) as i32
    }
    .clamp(1, 32);
    let rows = if count * 3 > a.w { 2 } else { 1 };
    let across = (count + rows - 1) / rows;
    let w = ((a.w + 1) / across - 1).clamp(1, 8);
    let h = ((a.h + 1) / rows - 1).clamp(1, 8);
    let y = a.y + (a.h - (h + 1) * rows + 1) / 2;
    for i in 0..count {
        let lit = (t.value - f64::from(i)).clamp(0.0, 1.0);
        let shine = near(f64::from(i) / t.value.max(1.0), t.phase, 0.3) * 0.5;
        let ink = theme::FILL.mix(color.mix(theme::INK_PRIMARY, shine), lit);
        let at = (a.x + i % across * (w + 1), y + i / across * (h + 1));
        canvas.rect(at, (w, h), ink);
    }
}

fn queue(canvas: &mut Canvas, a: Area, t: &Placed, color: Rgb) {
    // The door they wait at.
    canvas.rect((a.x + a.w - 1, a.y), (1, a.h), theme::LINE);
    let r = (f64::from(a.h) / 5.0).clamp(1.0, 2.2);
    let step = r * 2.0 + 2.0;
    let middle = f64::from(a.y) + f64::from(a.h) / 2.0;
    for i in 0..t.value.ceil().clamp(0.0, 64.0) as i32 {
        let x = f64::from(a.x + a.w) - 3.0 - r - f64::from(i) * step;
        if x < f64::from(a.x) + r {
            break;
        }
        let bob = ((t.phase - f64::from(i) / 7.0) * TAU).sin() * f64::from(a.h) / 6.0;
        let here = (t.value - f64::from(i)).clamp(0.0, 1.0);
        canvas.disc((x, middle + bob), r, color, here);
    }
}

/// A heartbeat: how high the line is at `u`, from -1 to 1, for a beat centered on zero.
fn heartbeat(u: f64) -> f64 {
    let bump = |at: f64, wide: f64| (-((u - at) / wide).powi(2)).exp();
    bump(0.0, 0.022) - 0.45 * bump(0.055, 0.02) - 0.2 * bump(-0.05, 0.018)
        + 0.22 * bump(0.16, 0.035)
}

fn beat(canvas: &mut Canvas, a: Area, t: &Placed, color: Rgb) {
    let base = f64::from(a.y) + f64::from(a.h) * 0.62;
    let high = f64::from(a.h) * 0.58;
    // Fixed in place; a bright head sweeps over it, as on a hospital monitor.
    let ys: Vec<f64> = (0..=a.w)
        .map(|dx| {
            let u = f64::from(dx) / f64::from(a.w);
            let shape = if t.pace > 0.0 {
                heartbeat(u - 0.4)
            } else {
                0.0
            };
            base - shape * high
        })
        .collect();
    for dx in 0..a.w {
        let behind = (t.phase - f64::from(dx) / f64::from(a.w)).rem_euclid(1.0);
        let glow = if t.pace > 0.0 {
            (1.0 - behind).powi(2)
        } else {
            0.0
        };
        let ink = theme::FILL.mix(color, 0.12 + 0.88 * glow);
        canvas.stroke(a.x + dx, (ys[dx as usize], ys[dx as usize + 1]), ink);
    }
}

fn trace(canvas: &mut Canvas, a: Area, t: &Placed, color: Rgb) {
    let high = t.recent.iter().copied().chain(t.usual).fold(1e-9, f64::max) * 1.15;
    let bottom = f64::from(a.y + a.h);
    let y_of = |v: f64| bottom - 1.0 - (v / high).clamp(0.0, 1.0) * f64::from(a.h - 1);
    let last = t.recent.len().saturating_sub(1) as f64;
    let at = |dx: i32| {
        let place = f64::from(dx) / f64::from(a.w) * last;
        let i = place as usize;
        let (from, to) = (t.recent[i], t.recent[(i + 1).min(last as usize)]);
        // Eased between readings, so the line bends instead of cornering.
        let u = place.fract();
        y_of(from + (to - from) * u * u * (3.0 - 2.0 * u))
    };
    if t.recent.is_empty() {
        return;
    }
    if let Some(usual) = t.usual {
        for dx in (0..a.w).step_by(3) {
            canvas.set(a.x + dx, y_of(usual) as i32, Some(theme::LINE));
        }
    }
    for dx in 0..a.w {
        let (from, to) = (at(dx), at(dx + 1));
        for y in from.max(to).ceil() as i32..a.y + a.h {
            canvas.blend(a.x + dx, y, color, 0.22);
        }
        let shine = near(f64::from(dx) / f64::from(a.w), t.phase, 0.12) * 0.6;
        canvas.stroke(a.x + dx, (from, to), color.mix(theme::INK_PRIMARY, shine));
    }
}

/// A lit stretch of a ring from 0 to `end` turns, with soft edges `soft` turns wide.
fn stretch(turn: f64, end: f64, soft: f64) -> f64 {
    ((end - turn) / soft + 0.5).clamp(0.0, 1.0)
}

/// `count` even segments with gaps between them.
fn segments(turn: f64, count: f64, lit: f64, soft: f64) -> f64 {
    let place = (turn * count).rem_euclid(1.0);
    let edge = (place.min(lit - place) / (soft * count) + 0.5).clamp(0.0, 1.0);
    if place > lit { 0.0 } else { edge }
}

fn core_radius(c: Cells) -> f64 {
    (c.w.min(c.h * 2) as f64) / 2.0 - 0.5
}

fn core_center(c: Cells) -> (f64, f64) {
    (c.x as f64 + c.w as f64 / 2.0, c.y as f64 * 2.0 + c.h as f64)
}

/// The reactor. Its rings are blended at their edges, so they read as curves and not as steps.
fn draw_core(canvas: &mut Canvas, c: Cells, t: &Placed, silent: bool) {
    let color = tone(t.heat, silent);
    let r = core_radius(c);
    let center = core_center(c);
    let alive = if t.pace > 0.0 && !silent { 1.0 } else { 0.25 };
    // Quarter turns at most per cycle, so eight frames a second still look like turning.
    let spin = t.phase / 4.0;
    // Steady, because a glow that breathes would repaint every cell behind the rings.
    canvas.glow(center, r, color, 0.2 * alive);
    let soft = |radius: f64| 1.0 / (TAU * radius.max(1.0));
    let outer = r * 0.95;
    canvas.ring(center, outer, 1.0, theme::LINE, &|turn| {
        0.7 * segments(turn - spin, 24.0, 0.4, soft(outer))
    });
    let main = r * 0.8;
    canvas.ring(center, main, (r * 0.12).max(1.2), color, &|turn| {
        (0.3 + 0.7 * alive) * segments(turn + spin, 12.0, 0.8, soft(main))
    });
    // Half way round is the usual pace, unless it has a real limit.
    let full = t
        .fraction
        .or_else(|| t.usual.filter(|u| *u > 0.0).map(|u| t.value / u / 2.0));
    let gauge = r * 0.64;
    canvas.ring(center, gauge, (r * 0.05).max(1.0), theme::FILL, &|_| 1.0);
    if let Some(full) = full {
        let end = full.clamp(0.0, 1.0);
        canvas.ring(
            center,
            gauge,
            (r * 0.05).max(1.0),
            theme::INK_PRIMARY,
            &|turn| stretch(turn, end, soft(gauge)) * if end > 0.0 { 1.0 } else { 0.0 },
        );
    }
    let hub = r * 0.52;
    canvas.disc(center, hub, theme::BG_CANVAS, 0.75);
    canvas.ring(center, hub, 1.0, color, &|turn| {
        alive * segments(turn - spin, 4.0, 0.55, soft(hub))
    });
    if let Some((digits, scale)) = big_number(c, t) {
        let w = digits.chars().count() as i32 * 4 * scale - scale;
        let x = center.0.round() as i32 - w / 2;
        let y = center.1.round() as i32 - 4 * scale;
        canvas.digits((x, y), &digits, scale, theme::INK_PRIMARY);
    }
}

/// The number in big digits, when they fit inside the hub.
fn big_number(c: Cells, t: &Placed) -> Option<(String, i32)> {
    let digits = t
        .text
        .split(' ')
        .next()?
        .trim_end_matches('\u{b0}')
        .to_owned();
    if !digits
        .chars()
        .all(|ch| ch.is_ascii_digit() || ".k%".contains(ch))
    {
        return None;
    }
    let scale = (core_radius(c) * 0.78 / (digits.len() as f64 * 4.0)).floor() as i32;
    (scale >= 1).then_some((digits, scale.min(4)))
}

fn label_core(fb: &mut FrameBuffer, c: Cells, t: &Placed) {
    let (x, y) = core_center(c);
    let row = (y / 2.0) as usize;
    let room = (core_radius(c) * 0.9) as usize;
    let unit = t.text.split_once(' ').map_or("", |(_, unit)| unit);
    let mut lines = Vec::new();
    let mut at = row + 1;
    match big_number(c, t) {
        Some((_, scale)) => at = row + scale as usize / 2 + 1,
        None => {
            lines.push((t.text.as_str(), theme::INK_PRIMARY));
            at -= 1;
        }
    }
    if big_number(c, t).is_some() && !unit.is_empty() {
        lines.push((unit, theme::INK_PRIMARY));
    }
    lines.push((t.label.as_str(), theme::INK_MUTED));
    for (i, (text, ink)) in lines.into_iter().enumerate() {
        let text = clip(text, room);
        let x = (x.round() as usize).saturating_sub(text.chars().count() / 2);
        fb.put_str(x, at + i, room, &text, ink, theme::BG_CANVAS, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric_core::facet::{SILENT_AFTER_MS, example_facets};

    fn page(models: &Models, cols: usize, rows: usize) -> String {
        let mut fb = FrameBuffer::new(cols, rows);
        render_model(&mut fb, &World::default(), models);
        fb.cells.iter().map(|c| c.ch).collect()
    }

    #[test]
    fn every_facet_shows_at_every_size() {
        let mut models = Models::default();
        models.observe(vec![example_facets(0)], 0);
        for (cols, rows) in [(80, 24), (100, 30), (160, 45), (240, 120)] {
            let text = page(&models, cols, rows);
            for f in &models.all[0].set().facets {
                assert!(text.contains(&f.label), "{cols}x{rows} lacks {}", f.label);
            }
        }
    }

    #[test]
    fn a_silent_model_says_so_and_stops_moving() {
        let mut models = Models::default();
        models.observe(vec![example_facets(0)], 1_000);
        assert!(models.step(0.125));
        models.observe(vec![example_facets(0)], SILENT_AFTER_MS + 5_000);
        assert!(!models.step(0.125));
        assert!(page(&models, 100, 30).contains("went quiet 20 seconds ago"));
    }

    #[test]
    fn with_no_model_the_page_says_how_to_connect_one() {
        assert!(page(&Models::default(), 80, 24).contains("fabric facets feed"));
    }

    #[test]
    fn the_model_on_screen_stays_when_another_appears() {
        let named = |name: &str| FacetSet {
            model: name.into(),
            ..example_facets(0)
        };
        let mut models = Models::default();
        models.observe(vec![named("b")], 0);
        models.observe(vec![named("a"), named("b")], 0);
        assert_eq!(models.current().unwrap().set().model, "b");
        models.turn(true);
        assert_eq!(models.current().unwrap().set().model, "a");
    }
}
