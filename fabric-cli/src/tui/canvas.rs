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
