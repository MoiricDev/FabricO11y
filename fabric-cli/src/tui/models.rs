#![forbid(unsafe_code)]
//! Pixel models of the machine's parts. Each is a picture of what it measures: its level is a
//! gauge, and `phase` moves only when the part does some work.

use super::canvas::Canvas;
use super::theme::{self, Rgb, severity_color};
use super::world::{Kind, Server};
use std::f64::consts::TAU;

/// Rows taken by a chassis lid and the face below it.
const HEAD: i32 = 10;
/// Scenes with less room draw every model at most this tall.
const SHORT: i32 = 18;
const LIQUID: Rgb = Rgb(58, 88, 110);

/// How tall a model stands, in pixels.
#[must_use]
pub fn height(kind: Kind, tall: bool) -> i32 {
    let full = match kind {
        Kind::Gpu => 28,
        Kind::Model => 26,
        Kind::Memory => 23,
        Kind::DiskIo => 22,
        Kind::Collector => 21,
        Kind::Cpu => 20,
        Kind::Mount | Kind::Agent => 18,
        Kind::Unit => 17,
    };
    if tall { full } else { full.min(SHORT) }
}

/// Colors that depend on how the part feels.
struct Skin {
    shell: Rgb,
    front: Rgb,
    trim: Rgb,
    lamp: Rgb,
}

/// Draws one part of the machine, centered on `foot` and standing on it.
pub fn draw(canvas: &mut Canvas, foot: (i32, i32), w: i32, tall: bool, s: &Server, phase: u32) {
    let h = height(s.kind, tall);
    let (x, y) = (foot.0 - w / 2, foot.1 - h);
    let skin = if s.asleep {
        Skin {
            shell: theme::BG_HERO,
            front: theme::BG_PANEL,
            trim: theme::FILL,
            lamp: theme::FILL,
        }
    } else {
        Skin {
            shell: theme::FILL,
            front: theme::BG_HERO,
            trim: theme::LINE,
            lamp: s
                .trouble
                .as_ref()
                .map_or(theme::ACCENT_OK, |t| severity_color(t.severity)),
        }
    };
    let at = (x, y);
    match s.kind {
        Kind::Gpu => gpu(canvas, at, (w, h), s, &skin, phase),
        Kind::Cpu => cpu(canvas, at, (w, h), s, &skin, phase),
        Kind::Memory => memory(canvas, at, (w, h), s, &skin, phase),
        Kind::DiskIo => hard_drive(canvas, at, (w, h), s, &skin, phase),
        Kind::Mount => tank(canvas, at, (w, h), s, &skin, phase),
        Kind::Model => printer(canvas, at, (w, h), s, &skin, phase),
        Kind::Agent => robot(canvas, at, (w, h), s, &skin, phase),
        Kind::Collector => radar(canvas, at, (w, h), s, &skin, phase),
        Kind::Unit => rack(canvas, at, (w, h), s, &skin),
    }
    if let Some(t) = &s.trouble
        && y >= 8
    {
        let color = severity_color(t.severity);
        let (sx, sy) = (foot.0 - 2, y - 8 - i32::from(y > 8));
        canvas.rect((sx + 1, sy), (3, 7), color);
        canvas.rect((sx, sy + 1), (5, 5), color);
        canvas.rect((sx + 2, sy + 1), (1, 3), theme::INK_DARK);
        canvas.set(sx + 2, sy + 5, Some(theme::INK_DARK));
    }
}

fn chassis(canvas: &mut Canvas, (x, y): (i32, i32), (w, h): (i32, i32), skin: &Skin) {
    canvas.rect((x, y + 1), (w, h - 1), skin.shell);
    canvas.rect((x + 1, y), (w - 2, 1), skin.trim);
    canvas.rect((x + 1, y + 1), (w - 2, h - 2), skin.front);
}

/// A little screen, seven pixels high, with a mood on it.
fn face(canvas: &mut Canvas, (x, y): (i32, i32), w: i32, s: &Server, skin: &Skin) {
    canvas.rect((x, y), (w, 7), theme::BG_CANVAS);
    features(canvas, (x + w / 2, y), s, theme::INK_PRIMARY, skin.lamp);
}

/// Eyes and a mouth, on whatever is already there.
fn features(canvas: &mut Canvas, (mid, y): (i32, i32), s: &Server, ink: Rgb, frown: Rgb) {
    if s.asleep {
        canvas.rect((mid - 3, y + 3), (2, 1), theme::LINE);
        canvas.rect((mid + 2, y + 3), (2, 1), theme::LINE);
        return;
    }
    let sad = s.trouble.is_some();
    for eye in [mid - 2, mid + 2] {
        canvas.rect((eye, y + 1), (1, if sad { 1 } else { 2 }), ink);
    }
    // The mouth's ends, then its middle. A clear row keeps it apart from the eyes.
    let (ends, middle, ink) = if sad {
        (y + 5, y + 4, frown)
    } else {
        (y + 4, y + 5, ink)
    };
    let reach = 2;
    canvas.set(mid - reach, ends, Some(ink));
    canvas.set(mid + reach, ends, Some(ink));
    canvas.rect((mid - reach + 1, middle), (reach * 2 - 1, 1), ink);
}

/// How many of `count` lights a load turns on. Anything above zero lights at least one.
fn lit(load: Option<u8>, count: i32) -> i32 {
    (i32::from(load.unwrap_or(0)) * count + 99) / 100
}

/// A graphics card. The fans turn with utilization, and the edge light is a gauge of it.
fn gpu(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    chassis(canvas, (x, y), (w, h), skin);
    face(canvas, (x + 2, y + 2), w - 4, s, skin);
    let room = h - HEAD - 2;
    let (fans, r) = if room >= 15 { (2, 3) } else { (1, 2) };
    for i in 0..fans {
        let center = (x + 2 + r, y + HEAD + r + i * (2 * r + 2));
        fan(canvas, center, r, phase + i as u32 * 3, s.asleep);
    }
    let on = lit(s.load, room);
    for i in 0..room {
        let color = if i < on { skin.lamp } else { skin.shell };
        canvas.rect((x + w - 3, y + h - 3 - i), (1, 1), color);
    }
    // The card's edge connector.
    for dx in (2..w - 4).step_by(2) {
        canvas.set(x + dx, y + h - 1, Some(theme::DUCK));
    }
}

fn fan(canvas: &mut Canvas, (cx, cy): (i32, i32), r: i32, phase: u32, asleep: bool) {
    const BLADES: f64 = 3.0;
    const STEPS: u32 = 4;
    let turn = f64::from(phase % STEPS) / f64::from(STEPS);
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy > r * r + r {
                continue;
            }
            let at = f64::from(dy).atan2(f64::from(dx)) / TAU * BLADES - turn;
            let color = if dx == 0 && dy == 0 {
                theme::INK_PRIMARY
            } else if at.rem_euclid(1.0) < 0.45 {
                if asleep {
                    theme::FILL
                } else {
                    theme::INK_MUTED
                }
            } else {
                theme::BG_CANVAS
            };
            canvas.set(cx + dx, cy + dy, Some(color));
        }
    }
}

/// A chip on its pins. Lit tiles are the busy share, and work hops between them.
fn cpu(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    for (i, dy) in (2..h - 2).step_by(2).enumerate() {
        let pulse = s.motion > 0 && (i as u32 + phase).is_multiple_of(4);
        let color = if pulse { skin.lamp } else { skin.trim };
        canvas.set(x, y + dy, Some(color));
        canvas.set(x + w - 1, y + dy, Some(color));
    }
    let (x, w) = (x + 1, w - 2);
    chassis(canvas, (x, y), (w, h), skin);
    face(canvas, (x + 1, y + 2), w - 2, s, skin);
    let (across, down) = ((w - 1) / 3, (h - HEAD - 1) / 3);
    let tiles = across * down;
    let on = lit(s.load, tiles);
    for i in 0..tiles {
        // A step that shares no factor with 6 or 9 visits every tile.
        let turn = (i * 5 + phase as i32 % tiles) % tiles;
        let color = if turn < on { skin.lamp } else { skin.shell };
        let at = (x + 1 + (i % across) * 3, y + HEAD + (i / across) * 3);
        canvas.rect(at, (2, 2), color);
    }
}

/// Three memory sticks that fill from the bottom. The top cell flickers as memory moves.
fn memory(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    chassis(canvas, (x, y), (w, HEAD), skin);
    face(canvas, (x + 2, y + 2), w - 4, s, skin);
    let cells = h - HEAD - 2;
    let on = lit(s.load, cells * 3);
    for stick in 0..3 {
        let sx = x + stick * (w - 3) / 2;
        canvas.rect((sx, y + HEAD), (3, h - HEAD), skin.shell);
        canvas.rect((sx, y + h - 1), (3, 1), theme::DUCK);
        for cell in 0..cells {
            // Cells fill row by row, so the level reads straight across.
            let index = cell * 3 + stick;
            let settled = index < on - 1 || (index == on - 1 && phase.is_multiple_of(2));
            // Every third row is a gap between two chips.
            let color = match (settled, cell % 3) {
                (_, 2) => skin.shell,
                (true, _) => skin.lamp,
                (false, _) => theme::BG_HERO,
            };
            canvas.rect((sx, y + h - 2 - cell), (3, 1), color);
        }
    }
}

/// A hard drive. The platter turns and the arm seeks while bytes move.
fn hard_drive(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    chassis(canvas, (x, y), (w, h), skin);
    face(canvas, (x + 2, y + 2), w - 4, s, skin);
    let r = ((h - HEAD - 2) / 2).min(4);
    let (cx, cy) = (x + 2 + r, y + HEAD + r);
    for dy in -r..=r {
        for dx in -r..=r {
            let d = dx * dx + dy * dy;
            if d > r * r + r {
                continue;
            }
            let at = f64::from(dy).atan2(f64::from(dx)) / TAU - f64::from(phase % 8) / 8.0;
            let shine = d > 1 && at.rem_euclid(0.5) < 0.12;
            let color = match d {
                0 => theme::BG_CANVAS,
                _ if s.asleep => theme::FILL,
                _ if shine => theme::INK_PRIMARY,
                _ => theme::LINE,
            };
            canvas.set(cx + dx, cy + dy, Some(color));
        }
    }
    // The arm swings between the outer and inner tracks.
    let reach = r - 1 + [0, 1, 2, 1][phase as usize % 4].min(r - 1);
    let (px, py) = (x + w - 3, y + h - 3);
    for i in 0..=reach {
        canvas.set(px - i, py - i / 2, Some(skin.lamp));
    }
}

/// A tank filled to the filesystem's level. Waves and a bubble mean it is still filling.
fn tank(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    canvas.rect((x, y + 2), (w, h - 3), skin.shell);
    canvas.rect((x + 1, y + 1), (w - 2, h - 1), skin.shell);
    canvas.rect((x + 3, y), (w - 6, 2), skin.trim);
    let depth = h - 4;
    canvas.rect((x + 1, y + 3), (w - 2, depth), theme::BG_CANVAS);
    let sad = s.trouble.is_some();
    let (body, crest) = if sad {
        (skin.lamp, skin.lamp)
    } else {
        (LIQUID, theme::WATER)
    };
    let level = lit(s.load, depth);
    let top = y + 3 + depth - level;
    for dx in 1..w - 1 {
        // The wave dips below the level and never above it.
        let dip = i32::from(s.motion > 0 && (dx + phase as i32 % 4) % 4 < 2);
        canvas.rect((x + dx, top + dip), (1, level - dip), body);
        if level > dip {
            canvas.set(x + dx, top + dip, Some(crest));
        }
    }
    if s.motion > 0 && level > 3 {
        let up = phase as i32 % (level - 2);
        canvas.set(x + w - 3, y + h - 2 - up, Some(theme::INK_PRIMARY));
    }
    // The face floats behind the glass, dark where a bright liquid covers it.
    let eyes = y + 5;
    let ink = if sad && top <= eyes {
        theme::INK_DARK
    } else {
        theme::INK_PRIMARY
    };
    features(canvas, (x + w / 2, eyes), s, ink, ink);
}

/// A model server typing out its answer, a little faster the harder it works.
fn printer(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    const LENGTHS: [i32; 7] = [7, 5, 6, 3, 7, 6, 4];
    chassis(canvas, (x, y), (w, h), skin);
    canvas.rect((x + 3, y), (w - 6, 1), skin.lamp);
    face(canvas, (x + 2, y + 2), w - 4, s, skin);
    let (sx, sy, sh) = (x + 2, y + HEAD, h - HEAD - 2);
    canvas.rect((sx, sy), (w - 4, sh), theme::BG_CANVAS);
    // Four steps type one line, and then the page scrolls.
    let (newest, typed) = (phase / 4, phase as i32 % 4 + 1);
    let rows = sh / 2;
    for i in 0..rows {
        let whole = LENGTHS[(newest.wrapping_add((rows - 1 - i) as u32)) as usize % LENGTHS.len()]
            .min(w - 6);
        let last = i == 0;
        let (len, color) = if last {
            ((whole * typed + 3) / 4, skin.lamp)
        } else {
            (whole, skin.trim)
        };
        // Rows count from the bottom, where the newest line is.
        let line = sy + sh - 2 - i * 2;
        canvas.rect((sx + 1, line), (len, 1), color);
        if last && !s.asleep {
            canvas.set(sx + 1 + len, line, Some(theme::INK_PRIMARY));
        }
    }
}

/// A coding agent. It walks and waves its antenna light while it uses the CPU.
fn robot(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    let mid = x + w / 2;
    let step = phase % 2 == 1;
    canvas.rect((mid, y + 1), (1, 1), skin.trim);
    let bulb = if step { theme::INK_PRIMARY } else { skin.lamp };
    canvas.set(mid, y, Some(bulb));
    chassis(canvas, (x + 1, y + 2), (w - 2, 10), skin);
    face(canvas, (x + 2, y + 4), w - 4, s, skin);
    // Ears, body, arms, and feet.
    canvas.rect((x, y + 6), (1, 3), skin.trim);
    canvas.rect((x + w - 1, y + 6), (1, 3), skin.trim);
    let torso = h - 15;
    canvas.rect((mid - 3, y + 12), (7, torso), skin.shell);
    canvas.rect((mid - 1, y + 13), (3, 1), skin.lamp);
    let (left, right) = if step { (0, 1) } else { (1, 0) };
    canvas.rect((mid - 5, y + 12 + left), (2, 2), skin.trim);
    canvas.rect((mid + 4, y + 12 + right), (2, 2), skin.trim);
    for (dx, up) in [(-3, left), (1, right)] {
        canvas.rect((mid + dx, y + h - 3), (3, 3 - up), skin.trim);
    }
}

/// Fabric itself: a scope whose sweep moves once for every sample it takes.
fn radar(
    canvas: &mut Canvas,
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    s: &Server,
    skin: &Skin,
    phase: u32,
) {
    chassis(canvas, (x, y), (w, h), skin);
    face(canvas, (x + 2, y + 2), w - 4, s, skin);
    let r = ((h - HEAD - 2) / 2).min(4);
    let (cx, cy) = (x + w / 2, y + HEAD + r);
    let sweep = f64::from(phase % 8) / 8.0;
    for dy in -r..=r {
        for dx in -r..=r {
            let d = dx * dx + dy * dy;
            if d > r * r + r {
                continue;
            }
            let behind = (sweep - f64::from(dy).atan2(f64::from(dx)) / TAU).rem_euclid(1.0);
            let color = if s.asleep {
                theme::BG_CANVAS
            } else if d > (r - 1) * (r - 1) + r - 1 {
                skin.trim
            } else if d == 0 || !(0.04..=0.96).contains(&behind) {
                skin.lamp
            } else if behind < 0.25 {
                theme::FILL
            } else {
                theme::BG_CANVAS
            };
            canvas.set(cx + dx, cy + dy, Some(color));
        }
    }
}

/// A service that fell over, with its cable on the ground.
fn rack(canvas: &mut Canvas, (x, y): (i32, i32), (w, h): (i32, i32), s: &Server, skin: &Skin) {
    chassis(canvas, (x, y), (w - 2, h), skin);
    face(canvas, (x + 1, y + 2), w - 4, s, skin);
    for dy in (HEAD..h - 2).step_by(2) {
        canvas.rect((x + 2, y + dy), (w - 8, 1), skin.shell);
        canvas.set(x + w - 5, y + dy, Some(skin.lamp));
    }
    canvas.rect((x + w - 2, y + h - 1), (3, 1), skin.trim);
    canvas.rect((x + w, y + h - 2), (1, 1), theme::DUCK);
}
