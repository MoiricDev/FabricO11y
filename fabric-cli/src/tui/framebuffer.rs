#![forbid(unsafe_code)]
//! The deck's character grid. Tests read it cell by cell.

use super::theme::{self, Rgb};
use std::fmt::Write;

/// One character cell. `bg: None` leaves the terminal's own background, because
/// kmscon doesn't fill the full row height and painted areas come out striped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub bold: bool,
}

const BLANK: Cell = Cell {
    ch: ' ',
    fg: theme::INK,
    bg: None,
    bold: false,
};

/// Fixed-size cell grid. Writes outside it are dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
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
            cells: vec![BLANK; cols.saturating_mul(rows)],
        }
    }

    /// Writes `text` and returns the column after it. Text longer than `max_w`
    /// ends in an ellipsis. Control characters become `?`.
    #[allow(clippy::too_many_arguments)]
    pub fn put(
        &mut self,
        x: usize,
        y: usize,
        max_w: usize,
        text: &str,
        fg: Rgb,
        bg: Option<Rgb>,
        bold: bool,
    ) -> usize {
        let len = text.chars().count();
        let shown = len.min(max_w);
        for (i, ch) in text.chars().take(shown).enumerate() {
            let ch = if len > max_w && i + 1 == shown {
                '…'
            } else if ch.is_control() {
                '?'
            } else {
                ch
            };
            if x + i < self.cols && y < self.rows {
                self.cells[y * self.cols + x + i] = Cell { ch, fg, bg, bold };
            }
        }
        x + shown
    }

    /// Plain text on the terminal background.
    pub fn text(&mut self, x: usize, y: usize, max_w: usize, text: &str, fg: Rgb) -> usize {
        self.put(x, y, max_w, text, fg, None, false)
    }

    /// Text with one cell of padding on a filled background.
    pub fn chip(&mut self, x: usize, y: usize, text: &str, fg: Rgb, bg: Option<Rgb>) -> usize {
        self.put(x, y, usize::MAX, &format!(" {text} "), fg, bg, true)
    }

    /// Horizontal hairline.
    pub fn rule(&mut self, x: usize, y: usize, w: usize) {
        for col in x..(x + w).min(self.cols) {
            self.text(col, y, 1, "─", theme::FILL);
        }
    }

    /// One-row sparkline scaled from zero, newest at the right.
    pub fn sparkline(&mut self, x: usize, y: usize, w: usize, series: &[u64], fg: Rgb) {
        const BARS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let recent = &series[series.len().saturating_sub(w)..];
        let max = recent.iter().copied().max().unwrap_or(0).max(1);
        for (i, value) in recent.iter().enumerate() {
            let level = (u128::from(*value) * 7 / u128::from(max)) as usize;
            self.text(x + i, y, 1, BARS[level], fg);
        }
    }

    /// The characters of one row.
    #[must_use]
    pub fn row_text(&self, row: usize) -> String {
        self.cells[row * self.cols..(row + 1) * self.cols]
            .iter()
            .map(|cell| cell.ch)
            .collect()
    }

    /// One row as 24-bit ANSI, without a line ending.
    #[must_use]
    pub fn row_ansi(&self, row: usize) -> String {
        let mut out = String::with_capacity(self.cols * 4);
        let mut last: Option<Cell> = None;
        for cell in &self.cells[row * self.cols..(row + 1) * self.cols] {
            if last.is_none_or(|l| (l.fg, l.bg, l.bold) != (cell.fg, cell.bg, cell.bold)) {
                let weight = if cell.bold { 1 } else { 22 };
                let Rgb(r, g, b) = cell.fg;
                let _ = write!(out, "\x1b[{weight};38;2;{r};{g};{b}");
                let _ = match cell.bg {
                    Some(Rgb(r, g, b)) => write!(out, ";48;2;{r};{g};{b}m"),
                    None => write!(out, ";49m"),
                };
                last = Some(*cell);
            }
            out.push(cell.ch);
        }
        out.push_str("\x1b[0m");
        out
    }

    /// The whole grid as ANSI rows separated by `\r\n`.
    #[must_use]
    pub fn to_ansi(&self) -> String {
        (0..self.rows)
            .map(|row| self.row_ansi(row))
            .collect::<Vec<_>>()
            .join("\r\n")
    }
}
