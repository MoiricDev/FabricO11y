#![forbid(unsafe_code)]
//! A small terminal that floats over the planet and answers questions about it.

use super::ask::{EXAMPLES, Line, Reply};
use super::framebuffer::FrameBuffer;
use super::planet::{clip, wrap};
use super::theme::{self, Rgb};
use fabric_core::sanitize_terminal_text;

const MAX_INPUT: usize = 200;
/// Lines kept to scroll back through.
const MAX_LOG: usize = 400;
const BG: Rgb = theme::BG_PANEL;

#[derive(Debug)]
enum Entry {
    Asked(String),
    Answered(Line),
}

#[derive(Debug, Default)]
pub struct Console {
    pub open: bool,
    input: String,
    log: Vec<Entry>,
    asked: Vec<String>,
    /// How far back through `asked` the arrow keys have gone.
    recall: usize,
}

impl Console {
    pub fn type_char(&mut self, c: char) {
        if !c.is_control() && self.input.chars().count() < MAX_INPUT {
            self.input.push(c);
        }
    }

    pub fn backspace(&mut self) {
        self.input.pop();
    }

    /// Goes back or forward through earlier questions.
    pub fn recall(&mut self, older: bool) {
        self.recall = if older {
            (self.recall + 1).min(self.asked.len())
        } else {
            self.recall.saturating_sub(1)
        };
        self.input = self
            .asked
            .len()
            .checked_sub(self.recall)
            .and_then(|i| self.asked.get(i))
            .cloned()
            .unwrap_or_default();
    }

    /// Takes the typed question, if there is one.
    pub fn submit(&mut self) -> Option<String> {
        self.recall = 0;
        let question = std::mem::take(&mut self.input).trim().to_owned();
        (!question.is_empty()).then_some(question)
    }

    pub fn record(&mut self, question: &str, reply: Reply) {
        if self.asked.last().is_none_or(|last| last != question) {
            self.asked.push(question.to_owned());
        }
        self.log.push(Entry::Asked(question.to_owned()));
        self.log
            .extend(reply.lines.into_iter().map(Entry::Answered));
        let extra = self.log.len().saturating_sub(MAX_LOG);
        self.log.drain(..extra);
    }

    /// Draws the window over the bottom of the scene, so the models stay in view above it.
    pub fn render(&self, fb: &mut FrameBuffer) {
        let w = fb.cols.saturating_sub(6).min(84);
        let room = w - 6;
        let rows = self.rows(room);
        let tallest = (fb.rows * 9 / 20).max(12);
        let h = (rows.len() + 5).clamp(9, tallest);
        let (x, y) = ((fb.cols - w) / 2, fb.rows - h - 2);
        // A shadow lifts it off the page.
        fb.fill_rect(x + 2, y + 1, w, h, theme::BG_CANVAS);
        fb.draw_box(x, y, w, h, "ask fabric", theme::LINE, theme::ACCENT, BG);
        let close = " esc closes ";
        let at = x + w - close.len() - 2;
        fb.put_str(at, y, close.len(), close, theme::INK_MUTED, BG, false);

        let visible = h - 5;
        let from = rows.len().saturating_sub(visible);
        for (i, row) in rows[from..].iter().enumerate() {
            row.draw(fb, x + 3, y + 1 + i, room);
        }
        let line = y + h - 2;
        for col in x + 1..x + w - 1 {
            fb.set(col, line - 1, '─', theme::FILL, BG, false);
        }
        fb.put_str(x + 3, line, 2, "› ", theme::ACCENT, BG, true);
        // Long input scrolls, so the end being typed stays visible.
        let skip = self.input.chars().count().saturating_sub(room - 4);
        let typed: String = self.input.chars().skip(skip).collect();
        fb.put_str(x + 5, line, room - 3, &typed, theme::INK_PRIMARY, BG, false);
        let cursor = x + 5 + typed.chars().count();
        fb.set(cursor, line, ' ', theme::INK_DARK, theme::ACCENT, false);
    }

    fn rows(&self, room: usize) -> Vec<Row> {
        if self.log.is_empty() {
            let mut rows = vec![Row::text(
                "Ask about this machine. For example:",
                theme::INK_PRIMARY,
            )];
            rows.extend(EXAMPLES.map(|e| Row::text(&format!("  {e}"), theme::INK_MUTED)));
            return rows;
        }
        let mut rows = Vec::new();
        for entry in &self.log {
            match entry {
                Entry::Asked(q) => {
                    if !rows.is_empty() {
                        rows.push(Row::text("", theme::INK_MUTED));
                    }
                    let q = format!("› {}", sanitize_terminal_text(q));
                    rows.push(Row::text(&clip(&q, room), theme::ACCENT));
                }
                Entry::Answered(line) => match line {
                    Line::Lead(t) => rows.extend(Row::wrapped(t, room, theme::INK_PRIMARY)),
                    Line::Text(t) => rows.extend(Row::wrapped(t, room, theme::INK_MUTED)),
                    Line::Hint(t) => {
                        rows.push(Row::text(
                            &format!("  $ {}", sanitize_terminal_text(t)),
                            theme::ACCENT_OK,
                        ));
                    }
                    Line::Item(name, value, share) => rows.push(Row::Item(
                        sanitize_terminal_text(name),
                        sanitize_terminal_text(value),
                        *share,
                    )),
                },
            }
        }
        rows
    }
}

enum Row {
    Text(String, Rgb),
    Item(String, String, Option<u8>),
}

impl Row {
    fn text(text: &str, ink: Rgb) -> Self {
        Self::Text(text.to_owned(), ink)
    }

    fn wrapped(text: &str, room: usize, ink: Rgb) -> impl Iterator<Item = Self> {
        wrap(&sanitize_terminal_text(text), room)
            .into_iter()
            .map(move |line| Self::Text(line, ink))
    }

    fn draw(&self, fb: &mut FrameBuffer, x: usize, y: usize, room: usize) {
        match self {
            Self::Text(text, ink) => fb.put_str(x, y, room, text, *ink, BG, false),
            Self::Item(name, value, share) => item(fb, (x, y), room, name, value, *share, BG),
        }
    }
}

/// A name, its value, and a bar for its share of the whole.
pub fn item(
    fb: &mut FrameBuffer,
    (x, y): (usize, usize),
    room: usize,
    name: &str,
    value: &str,
    share: Option<u8>,
    bg: Rgb,
) {
    // Without room for a bar, the name gets its space.
    let name_w = if room < 46 { room / 2 } else { room * 2 / 5 }.min(28);
    let value_w = 20.min(room - name_w);
    let name = clip(name, name_w - 1);
    fb.put_str(x, y, name_w, &name, theme::INK_PRIMARY, bg, false);
    let value = clip(value, value_w - 1);
    fb.put_str(x + name_w, y, value_w, &value, theme::INK_MUTED, bg, false);
    let bar_w = (room - name_w - value_w).min(30);
    if let Some(share) = share
        && bar_w >= 6
    {
        let on = (usize::from(share.min(100)) * bar_w).div_ceil(100);
        for i in 0..bar_w {
            let ink = if i < on {
                theme::ACCENT_OK
            } else {
                theme::FILL
            };
            fb.set(x + name_w + value_w + i, y, '━', ink, bg, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(fb: &FrameBuffer) -> String {
        fb.cells.iter().map(|c| c.ch).collect()
    }

    #[test]
    fn the_window_fits_every_size_and_shows_the_latest_answer() {
        let mut console = Console::default();
        for i in 0..200 {
            let reply = Reply {
                lines: vec![Line::Lead(format!("answer {i} \u{1b}[31m"))],
                open: None,
            };
            console.record(&format!("question {i}"), reply);
        }
        "long "
            .repeat(60)
            .chars()
            .for_each(|c| console.type_char(c));
        for (cols, rows) in [(80, 24), (160, 45), (240, 120)] {
            let mut fb = FrameBuffer::new(cols, rows);
            console.render(&mut fb);
            let text = text(&fb);
            assert!(text.contains("answer 199") && !text.contains('\u{1b}'));
        }
        assert!(console.log.len() <= MAX_LOG);
    }

    #[test]
    fn arrows_walk_through_earlier_questions() {
        let mut console = Console::default();
        for q in ["cpu", "gpu"] {
            console.record(q, Reply::default());
        }
        console.recall(true);
        console.recall(true);
        console.recall(true);
        assert_eq!(console.input, "cpu");
        console.recall(false);
        assert_eq!(console.submit().as_deref(), Some("gpu"));
        assert_eq!(console.submit(), None);
    }
}
