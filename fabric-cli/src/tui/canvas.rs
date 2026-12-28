#![forbid(unsafe_code)]
//! Pixel art for terminals: each cell shows two square pixels, one above the other.

use super::framebuffer::FrameBuffer;
use super::theme::{self, Rgb};

pub struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<Option<Rgb>>,
}

/// Rows of palette letters; see [`ink`]. Anything else is see-through.
pub type Sprite<'a> = &'a [&'a str];

fn ink(letter: char) -> Option<Rgb> {
    Some(match letter {
        'o' => theme::INK_PRIMARY,
        'm' => theme::INK_MUTED,
        'l' => theme::LINE,
        'f' => theme::FILL,
        'r' => theme::BG_HERO,
        'k' => theme::BG_CANVAS,
        'y' => theme::DUCK,
        'a' => theme::ACCENT,
        'g' => theme::ACCENT_OK,
        'b' => theme::WATER,
        _ => return None,
    })
}

/// Rows of a small digit, three bits each.
const fn glyph(ch: char) -> [u8; 5] {
    match ch {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '.' => [0, 0, 0, 0, 2],
        'k' => [4, 5, 6, 5, 5],
        '%' => [5, 1, 2, 4, 5],
        _ => [0; 5],
    }
}

impl Canvas {
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            width: cols,
            height: rows * 2,
            pixels: vec![None; cols * rows * 2],
        }
    }

    /// Paints one pixel; `None` erases it. Pixels off the canvas are ignored.
    pub fn set(&mut self, x: i32, y: i32, color: Option<Rgb>) {
        if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y))
            && x < self.width
            && y < self.height
        {
            self.pixels[y * self.width + x] = color;
        }
    }

    pub fn rect(&mut self, (x, y): (i32, i32), (w, h): (i32, i32), color: Rgb) {
        for dy in 0..h {
            for dx in 0..w {
                self.set(x + dx, y + dy, Some(color));
            }
        }
    }

    pub fn sprite(&mut self, (x, y): (i32, i32), rows: Sprite<'_>, mirrored: bool) {
        for (dy, row) in (0..).zip(rows) {
            let last = row.len() as i32 - 1;
            for (dx, letter) in (0..).zip(row.chars()) {
                if let Some(color) = ink(letter) {
                    let dx = if mirrored { last - dx } else { dx };
                    self.set(x + dx, y + dy, Some(color));
                }
            }
        }
    }

    /// Lays `alpha` of a color over what is there.
    pub fn blend(&mut self, x: i32, y: i32, color: Rgb, alpha: f64) {
        if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y))
            && x < self.width
            && y < self.height
            && alpha > 0.0
        {
            let pixel = &mut self.pixels[y * self.width + x];
            *pixel = Some(pixel.unwrap_or(theme::BG_CANVAS).mix(color, alpha));
        }
    }

    /// Visits every pixel within `reach` of a point with its offset and distance from it.
    fn around(
        &mut self,
        (cx, cy): (f64, f64),
        reach: f64,
        ink: &dyn Fn(f64, f64, f64) -> (Rgb, f64),
    ) {
        for y in (cy - reach).floor() as i32..=(cy + reach).ceil() as i32 {
            for x in (cx - reach).floor() as i32..=(cx + reach).ceil() as i32 {
                let (dx, dy) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let (color, alpha) = ink(dx, dy, dx.hypot(dy));
                self.blend(x, y, color, alpha);
            }
        }
    }

    /// A filled circle with a soft edge.
    pub fn disc(&mut self, center: (f64, f64), r: f64, color: Rgb, alpha: f64) {
        self.around(center, r + 1.0, &|_, _, d| {
            (color, (r + 0.5 - d).clamp(0.0, 1.0) * alpha)
        });
    }

    /// Light that fades out toward `r`.
    pub fn glow(&mut self, center: (f64, f64), r: f64, color: Rgb, alpha: f64) {
        self.around(center, r, &|_, _, d| {
            (color, (1.0 - d / r).max(0.0) * alpha)
        });
    }

    /// A soft-edged ring. `lit` gives its strength at each turn, 0 to 1 clockwise from the top.
    pub fn ring(
        &mut self,
        center: (f64, f64),
        r: f64,
        thick: f64,
        color: Rgb,
        lit: &dyn Fn(f64) -> f64,
    ) {
        self.around(center, r + thick, &|dx, dy, d| {
            let cover = (thick / 2.0 + 0.5 - (d - r).abs()).clamp(0.0, 1.0);
            if cover == 0.0 {
                return (color, 0.0);
            }
            let turn = (dx.atan2(-dy) / std::f64::consts::TAU).rem_euclid(1.0);
            (color, cover * lit(turn))
        });
    }

    /// One column of a line that goes from one height to the next, with soft ends.
    pub fn stroke(&mut self, x: i32, (from, to): (f64, f64), color: Rgb) {
        let (top, bottom) = (from.min(to) - 0.5, from.max(to) + 0.5);
        for y in top.floor() as i32..=bottom.floor() as i32 {
            let cover = (bottom.min(f64::from(y) + 1.0) - top.max(f64::from(y))).clamp(0.0, 1.0);
            self.blend(x, y, color, cover);
        }
    }

    /// Digits three by five blocks in size, each block `scale` pixels wide.
    pub fn digits(&mut self, (x, y): (i32, i32), text: &str, scale: i32, color: Rgb) {
        for (i, ch) in (0..).zip(text.chars()) {
            for (row, bits) in (0..).zip(glyph(ch)) {
                for col in 0..3 {
                    if bits & (4 >> col) != 0 {
                        let at = (x + (i * 4 + col) * scale, y + row * scale);
                        self.rect(at, (scale, scale), color);
                    }
                }
            }
        }
    }

    /// Copies the picture onto `fb`, starting at row `top`.
    pub fn paint(&self, fb: &mut FrameBuffer, top: usize) {
        for row in 0..self.height / 2 {
            for col in 0..self.width {
                let upper = self.pixels[row * 2 * self.width + col];
                let lower = self.pixels[(row * 2 + 1) * self.width + col];
                let back = theme::BG_CANVAS;
                let (ch, fg, bg) = match (upper, lower) {
                    (None, None) => continue,
                    (Some(a), Some(b)) if a == b => (' ', a, a),
                    (Some(a), b) => ('▀', a, b.unwrap_or(back)),
                    (None, Some(b)) => ('▄', b, back),
                };
                fb.set(col, top + row, ch, fg, bg, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_holds_two_pixels_and_strays_are_ignored() {
        let mut canvas = Canvas::new(3, 1);
        canvas.sprite((0, 0), &["o.", "ga"], false);
        for (x, y) in [(-1, 0), (0, -1), (3, 0), (0, 2)] {
            canvas.set(x, y, Some(theme::ACCENT));
        }
        let mut fb = FrameBuffer::new(3, 1);
        canvas.paint(&mut fb, 0);
        let cells: Vec<_> = fb.cells.iter().map(|c| (c.ch, c.fg, c.bg)).collect();
        assert_eq!(cells[0], ('▀', theme::INK_PRIMARY, theme::ACCENT_OK));
        assert_eq!(cells[1], ('▄', theme::ACCENT, theme::BG_CANVAS));
        assert_eq!(cells[2].0, ' ');
    }

    #[test]
    fn a_mirrored_sprite_faces_the_other_way() {
        let mut canvas = Canvas::new(3, 1);
        canvas.sprite((0, 0), &["o.g"], true);
        assert_eq!(canvas.pixels[0], Some(theme::ACCENT_OK));
        assert_eq!(canvas.pixels[2], Some(theme::INK_PRIMARY));
    }
}
