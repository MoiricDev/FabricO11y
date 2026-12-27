#![forbid(unsafe_code)]
//! Deterministic 2D Truecolor FrameBuffer with smooth block-bar sparklines, 2D
//! segmented saturation heatmaps, and synchronized vertical Change Annotation markers.

use super::theme::{self, Rgb};
use fabric_core::SERIES_GAP;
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

    /// Renders a filled vertical block-bar sparkline (`▁`..`█`) with synchronized
    /// vertical Change Annotation markers (`│` in amber/gold) drawn on top so markers
    /// are never overwritten by the bars.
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
        const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let measured = || series.iter().copied().filter(|v| *v != SERIES_GAP);
        let Some(min_v) = measured().min() else {
            return;
        };
        if w == 0 || h == 0 {
            return;
        }
        let max_v = measured().max().unwrap_or(1).max(1);
        let span = max_v.saturating_sub(min_v).max(1);
        let total_steps = h * 8;

        // Smooth filled-area bar sparkline: 8 sub-steps per cell row, baseline at the bottom.
        for col in 0..w {
            let idx = (col * series.len()) / w;
            let v = series[idx.min(series.len() - 1)];
            let filled = if v == SERIES_GAP {
                0
            } else {
                // Widened because byte-valued series would overflow `u64` here.
                let steps = total_steps.saturating_sub(1) as u128;
                let norm = u128::from(v.saturating_sub(min_v)) * steps / u128::from(span);
                (norm as usize + 1).min(total_steps)
            };
            for row in 0..h {
                if marker_cols.contains(&col) {
                    self.set(x + col, y + row, '│', theme::ACCENT_MARKER, bg, true);
                    continue;
                }
                let steps = filled.saturating_sub((h - 1 - row) * 8);
                let ch = match steps {
                    0 => ' ',
                    n if n >= 8 => '█',
                    n => BARS[n - 1],
                };
                self.set(x + col, y + row, ch, fg, bg, steps >= 8);
            }
        }
    }

    /// Renders a 2D saturation heatmap (`rows x cols`) using `▉` glyphs whose 1/8 gutter
    /// segments every cell, so 1-of-N hot outliers stand out without a solid blinding band.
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
                // `▉` (7/8 block) leaves a crisp 1/8 gap so cells read as a segmented grid.
                self.set(x + col, y + row, '▉', fg, bg, val >= 90);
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
