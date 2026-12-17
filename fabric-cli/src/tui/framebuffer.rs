#![forbid(unsafe_code)]
//! Deterministic 2D Truecolor FrameBuffer with Braille sparklines, 2D
//! saturation heatmaps, and synchronized vertical Change Annotation markers.

use super::theme::{self, Rgb};
use std::fmt::Write;

/// One character cell in the TUI framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: theme::INK_PRIMARY,
            bg: theme::BG_CANVAS,
            bold: false,
        }
    }
}

/// Fixed-dimension 2D cell grid (`cols x rows`, default `160x45`).
#[derive(Debug, Clone)]
pub struct FrameBuffer {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Cell>,
}

impl FrameBuffer {
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols.saturating_mul(rows)],
        }
    }

    pub fn set(&mut self, x: usize, y: usize, ch: char, fg: Rgb, bg: Rgb, bold: bool) {
        if x < self.cols && y < self.rows {
            self.cells[y * self.cols + x] = Cell { ch, fg, bg, bold };
        }
    }

    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, bg: Rgb) {
        for row in y..y.saturating_add(h).min(self.rows) {
            for col in x..x.saturating_add(w).min(self.cols) {
                self.set(col, row, ' ', theme::INK_PRIMARY, bg, false);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put_str(
        &mut self,
        x: usize,
        y: usize,
        max_w: usize,
        text: &str,
        fg: Rgb,
        bg: Rgb,
        bold: bool,
    ) {
        if y >= self.rows || max_w == 0 {
            return;
        }
        for (i, ch) in text.chars().take(max_w).enumerate() {
            self.set(x + i, y, ch, fg, bg, bold);
        }
    }

    /// Draws a clean single-line box with a bold title in the top border.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_box(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        title: &str,
        border: Rgb,
        title_fg: Rgb,
        bg: Rgb,
    ) {
        if w < 2 || h < 2 {
            return;
        }
        self.fill_rect(x, y, w, h, bg);
        self.set(x, y, '┌', border, bg, false);
        self.set(x + w - 1, y, '┐', border, bg, false);
        self.set(x, y + h - 1, '└', border, bg, false);
        self.set(x + w - 1, y + h - 1, '┘', border, bg, false);
        for col in (x + 1)..(x + w - 1) {
            self.set(col, y, '─', border, bg, false);
            self.set(col, y + h - 1, '─', border, bg, false);
        }
        for row in (y + 1)..(y + h - 1) {
            self.set(x, row, '│', border, bg, false);
            self.set(x + w - 1, row, '│', border, bg, false);
        }
        if w > 4 && !title.is_empty() {
            let max_title = w.saturating_sub(4);
            let label = format!(" {title} ");
            self.put_str(x + 2, y, max_title, &label, title_fg, bg, true);
        }
    }

    /// Renders a multi-row Unicode Braille sparkline (`⠀`..`⣿`) with synchronized
    /// vertical Change Annotation markers (`|` in amber/gold).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_braille_sparkline(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        series: &[u64],
        marker_cols: &[usize],
        fg: Rgb,
        bg: Rgb,
    ) {
        if w == 0 || h == 0 || series.is_empty() {
            return;
        }
        let max_v = series.iter().copied().max().unwrap_or(1).max(1);
        let min_v = series.iter().copied().min().unwrap_or(0);
        let span = max_v.saturating_sub(min_v).max(1);
        let total_dots_y = h * 4;

        // Filled-area Braille sparkline (btop-style): fill dots from curve down to baseline.
        let mut grid = vec![vec![0u8; w]; h];
        let total_dots_x = w * 2;
        for dx in 0..total_dots_x {
            let idx = (dx * series.len()) / total_dots_x;
            let v = series[idx.min(series.len() - 1)];
            let norm = ((v.saturating_sub(min_v)) * (total_dots_y.saturating_sub(1) as u64)) / span;
            let top_dot = total_dots_y.saturating_sub(1).saturating_sub(norm as usize);
            let cell_col = dx / 2;
            let sub_x = dx % 2;
            for dot_y in top_dot..total_dots_y {
                let cell_row = dot_y / 4;
                let sub_y = dot_y % 4;
                let bit = braille_bit(sub_x, sub_y);
                if cell_row < h && cell_col < w {
                    grid[cell_row][cell_col] |= bit;
                }
            }
        }

        for (row, grid_row) in grid.iter().enumerate() {
            for (col, &bits) in grid_row.iter().enumerate() {
                if marker_cols.contains(&col) {
                    self.set(x + col, y + row, '│', theme::ACCENT_MARKER, bg, true);
                } else {
                    let ch = char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' ');
                    self.set(x + col, y + row, ch, fg, bg, false);
                }
            }
        }
    }

    /// Renders a 2D saturation heatmap (`rows x cols`) using dense block glyphs (`█`)
    /// so 1-of-N hot outliers stand out immediately without fleet averaging.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_heatmap(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        matrix: &[Vec<u8>],
        marker_cols: &[usize],
        bg: Rgb,
    ) {
        if w == 0 || h == 0 || matrix.is_empty() {
            return;
        }
        for row in 0..h {
            let src_row = &matrix[(row * matrix.len()) / h];
            if src_row.is_empty() {
                continue;
            }
            for col in 0..w {
                if marker_cols.contains(&col) {
                    self.set(x + col, y + row, '│', theme::ACCENT_MARKER, bg, true);
                    continue;
                }
                let val = src_row[(col * src_row.len()) / w];
                let fg = theme::heatmap_color(val);
                let ch = match val {
                    0..=24 => '░',
                    25..=49 => '▒',
                    50..=74 => '▓',
                    _ => '█',
                };
                self.set(x + col, y + row, ch, fg, bg, val >= 90);
            }
        }
    }

    /// Serializes the framebuffer into 24-bit Truecolor ANSI lines (`rows` lines exact).
    #[must_use]
    pub fn to_ansi(&self) -> String {
        let mut out = String::with_capacity(self.cols * self.rows * 8);
        for row in 0..self.rows {
            let mut last_fg: Option<Rgb> = None;
            let mut last_bg: Option<Rgb> = None;
            let mut last_bold = false;
            for col in 0..self.cols {
                let cell = self.cells[row * self.cols + col];
                if last_fg != Some(cell.fg) || last_bg != Some(cell.bg) || last_bold != cell.bold {
                    let bold_s = if cell.bold { "1;" } else { "22;" };
                    let _ = write!(
                        out,
                        "\x1b[{bold_s}38;2;{};{};{};48;2;{};{};{}m",
                        cell.fg.0, cell.fg.1, cell.fg.2, cell.bg.0, cell.bg.1, cell.bg.2
                    );
                    last_fg = Some(cell.fg);
                    last_bg = Some(cell.bg);
                    last_bold = cell.bold;
                }
                out.push(cell.ch);
            }
            out.push_str("\x1b[0m");
            if row + 1 < self.rows {
                out.push('\n');
            }
        }
        out
    }
}

const fn braille_bit(sub_x: usize, sub_y: usize) -> u8 {
    match (sub_x, sub_y) {
        (0, 0) => 0x01,
        (0, 1) => 0x02,
        (0, 2) => 0x04,
        (1, 0) => 0x08,
        (1, 1) => 0x10,
        (1, 2) => 0x20,
        (0, 3) => 0x40,
        _ => 0x80,
    }
}
