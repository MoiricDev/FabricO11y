#![forbid(unsafe_code)]
//! Line art in Braille dots: every terminal cell holds a grid of 2x4 dots and one color.

use super::framebuffer::FrameBuffer;
use super::theme::Rgb;

/// Dots per cell, across and down.
pub const DOTS: (usize, usize) = (2, 4);

/// Bit of a Braille pattern for the dot at `[y][x]` within a cell.
const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

pub type Point = (f64, f64);

pub struct Canvas {
    cols: usize,
    rows: usize,
    cells: Vec<(u8, Rgb)>,
}

/// A turned and moved drawing position. Local `y` points up.
#[derive(Clone, Copy)]
pub struct Place {
    pub origin: Point,
    /// Radians, clockwise.
    pub turn: f64,
    pub scale: f64,
}

impl Place {
    #[must_use]
    pub fn at(self, (x, y): Point) -> Point {
        let (sin, cos) = self.turn.sin_cos();
        let (x, y) = (x * self.scale, y * self.scale);
        (
            self.origin.0 + x * cos + y * sin,
            self.origin.1 + x * sin - y * cos,
        )
    }
}

impl Canvas {
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cells: vec![(0, Rgb(0, 0, 0)); cols * rows],
        }
    }

    fn cell(&mut self, x: f64, y: f64) -> Option<(&mut (u8, Rgb), u8)> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (x, y) = (x as usize, y as usize);
        let (col, row) = (x / DOTS.0, y / DOTS.1);
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let bit = BITS[y % DOTS.1][x % DOTS.0];
        Some((&mut self.cells[row * self.cols + col], bit))
    }

    pub fn dot(&mut self, (x, y): Point, ink: Rgb) {
        if let Some((cell, bit)) = self.cell(x.round(), y.round()) {
            cell.0 |= bit;
            cell.1 = ink;
        }
    }

    /// A solid block centered on a point. It is never turned, so small marks stay crisp.
    pub fn block(&mut self, (x, y): Point, (w, h): (u8, u8), ink: Rgb) {
        let left = (x - f64::from(w - 1) / 2.0).round();
        let top = (y - f64::from(h - 1) / 2.0).round();
        for dy in 0..h {
            for dx in 0..w {
                self.dot((left + f64::from(dx), top + f64::from(dy)), ink);
            }
        }
    }

    pub fn line(&mut self, points: &[Point], ink: Rgb) {
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0);
            for i in 0..=steps as usize {
                let t = i as f64 / steps;
                self.dot((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t), ink);
            }
        }
    }

    /// Fills a convex shape: with `ink`, or by erasing whatever is behind it.
    pub fn fill(&mut self, shape: &[Point], ink: Option<Rgb>) {
        let bound = |pick: fn(&Point) -> f64| {
            shape
                .iter()
                .map(pick)
                .fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
        };
        let ((x0, x1), (y0, y1)) = (bound(|p| p.0), bound(|p| p.1));
        let limit = ((self.cols * DOTS.0) as f64, (self.rows * DOTS.1) as f64);
        let mut y = y0.floor().max(0.0);
        while y <= y1.min(limit.1) {
            let mut x = x0.floor().max(0.0);
            while x <= x1.min(limit.0) {
                if inside(shape, (x, y)) {
                    match ink {
                        Some(ink) => self.dot((x, y), ink),
                        None => {
                            if let Some((cell, bit)) = self.cell(x, y) {
                                cell.0 &= !bit;
                            }
                        }
                    }
                }
                x += 1.0;
            }
            y += 1.0;
        }
    }

    /// An outlined shape that hides what is behind it.
    pub fn shape(&mut self, points: &[Point], ink: Rgb) {
        self.fill(points, None);
        self.line(points, ink);
        if let (Some(&first), Some(&last)) = (points.first(), points.last()) {
            self.line(&[last, first], ink);
        }
    }

    /// Copies every drawn cell onto `fb`, starting at row `top`.
    pub fn paint(&self, fb: &mut FrameBuffer, top: usize, bg: Rgb) {
        for (i, &(bits, ink)) in self.cells.iter().enumerate() {
            if let Some(ch) = char::from_u32(0x2800 + u32::from(bits)).filter(|_| bits != 0) {
                fb.set(i % self.cols, top + i / self.cols, ch, ink, bg, false);
            }
        }
    }
}

/// Points around an ellipse.
#[must_use]
pub fn ellipse(center: Point, rx: f64, ry: f64) -> Vec<Point> {
    (0..36)
        .map(|i| {
            let (sin, cos) = (f64::from(i) * 10.0).to_radians().sin_cos();
            (center.0 + cos * rx, center.1 + sin * ry)
        })
        .collect()
}

fn inside(shape: &[Point], p: Point) -> bool {
    let mut sign = 0.0_f64;
    for (i, a) in shape.iter().enumerate() {
        let b = shape[(i + 1) % shape.len()];
        let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
        if cross.abs() > 1e-9 {
            if sign * cross < 0.0 {
                return false;
            }
            sign = cross;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Rgb = Rgb(1, 2, 3);

    #[test]
    fn dots_map_to_braille_and_stay_inside_the_canvas() {
        let mut canvas = Canvas::new(2, 1);
        canvas.dot((0.0, 0.0), INK);
        canvas.dot((3.0, 3.0), INK);
        for outside in [(-1.0, 0.0), (0.0, -3.0), (4.0, 0.0), (0.0, 4.0)] {
            canvas.dot(outside, INK);
        }
        let mut fb = FrameBuffer::new(2, 1);
        canvas.paint(&mut fb, 0, INK);
        let drawn: String = fb.cells.iter().map(|c| c.ch).collect();
        assert_eq!(drawn, "\u{2801}\u{2880}");
    }

    #[test]
    fn a_shape_hides_what_it_covers() {
        let mut canvas = Canvas::new(4, 2);
        canvas.line(&[(0.0, 4.0), (7.0, 4.0)], INK);
        canvas.shape(&[(1.0, 1.0), (6.0, 1.0), (6.0, 7.0), (1.0, 7.0)], INK);
        let lit = |c: &Canvas, x: usize, y: usize| {
            c.cells[y / 4 * c.cols + x / 2].0 & BITS[y % 4][x % 2] != 0
        };
        assert!(lit(&canvas, 0, 4) && lit(&canvas, 1, 4), "outside and edge");
        assert!(!lit(&canvas, 3, 4), "the line behind the shape is hidden");
    }
}
