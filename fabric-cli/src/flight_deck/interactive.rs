//! The live loop behind `fabric flight-deck --interactive`.

use super::deck::{self, Focus};
use super::framebuffer::FrameBuffer;
use super::source::SAMPLE_PERIOD;
use super::terminal::{self, Key, RawTerminal};
use super::{MAX_COLS, MAX_ROWS};
use fabric_core::flight_deck::{FlightDeckView, TelemetrySourcePort, project_flight_deck};
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

/// How often keys and the terminal size are checked.
const TICK: Duration = Duration::from_millis(100);
/// Age at which the screen says its readings are old.
const STALLED: Duration = Duration::from_secs(10);

/// Samples on its own thread, so a slow reading never blocks a key press.
fn start_sampling(mut source: Box<dyn TelemetrySourcePort + Send>) -> Receiver<FlightDeckView> {
    let (sender, views) = sync_channel(1);
    std::thread::spawn(move || {
        loop {
            let started = Instant::now();
            if sender.send(project_flight_deck(&source.sample())).is_err() {
                return;
            }
            std::thread::sleep(SAMPLE_PERIOD.saturating_sub(started.elapsed()));
        }
    });
    views
}

/// Runs until `q`, `Ctrl-C`, or the terminal closes.
pub(super) fn run(source: Box<dyn TelemetrySourcePort + Send>, mut focus: Focus) -> i32 {
    let _terminal = match RawTerminal::enter() {
        Ok(terminal) => terminal,
        Err(error) => {
            eprintln!("fabric flight-deck --interactive needs a terminal: {error}");
            return 1;
        }
    };
    let views = start_sampling(source);
    let mut view: Option<FlightDeckView> = None;
    let mut sampled = Instant::now();
    let mut screen: Option<FrameBuffer> = None;
    let mut last_scroll = 0;
    loop {
        match views.try_recv() {
            Ok(next) => {
                view = Some(next);
                sampled = Instant::now();
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
        }
        let age = sampled.elapsed();
        focus.stalled_s = (age >= STALLED).then_some(age.as_secs());

        let (cols, rows) = terminal::size().unwrap_or((deck::MIN_COLS, deck::MIN_ROWS));
        let mut next = FrameBuffer::new(cols.min(MAX_COLS), rows.min(MAX_ROWS));
        if let Some(view) = &view {
            last_scroll = deck::render(&mut next, view, focus);
            focus.scroll = focus.scroll.min(last_scroll);
        } else {
            next.text(1, 0, cols, "Reading this host…", super::theme::MUTED);
        }
        if draw(screen.as_ref(), &next).is_err() {
            return 1;
        }
        screen = Some(next);

        let Ok(keys) = terminal::read_keys(TICK) else {
            return 0;
        };
        for key in keys {
            if key == Key::Quit {
                return 0;
            }
            focus = step(focus, key, last_scroll);
        }
    }
}

/// Applies one key to the focus.
fn step(mut focus: Focus, key: Key, last_scroll: usize) -> Focus {
    const SECTIONS: usize = 5;
    match key {
        Key::Section(section) => {
            focus.section = section;
            focus.open = true;
            focus.scroll = 0;
        }
        Key::Open if !focus.open => {
            focus.open = true;
            focus.scroll = 0;
        }
        Key::Back => focus.open = false,
        Key::Down if focus.open => focus.scroll = (focus.scroll + 1).min(last_scroll),
        Key::Up if focus.open => focus.scroll = focus.scroll.saturating_sub(1),
        Key::Down => focus.section = (focus.section + 1) % SECTIONS,
        Key::Up => focus.section = (focus.section + SECTIONS - 1) % SECTIONS,
        Key::Open | Key::Quit => {}
    }
    focus
}

/// Writes the rows that changed, each addressed by its own position.
fn draw(before: Option<&FrameBuffer>, now: &FrameBuffer) -> io::Result<()> {
    let before = before.filter(|fb| (fb.cols, fb.rows) == (now.cols, now.rows));
    let mut out = String::new();
    if before.is_none() {
        out.push_str("\x1b[0m\x1b[2J");
    }
    for row in 0..now.rows {
        let cells = row * now.cols..(row + 1) * now.cols;
        if before.is_none_or(|fb| fb.cells[cells.clone()] != now.cells[cells]) {
            let _ = write!(out, "\x1b[{};1H{}", row + 1, now.row_ansi(row));
        }
    }
    if out.is_empty() {
        return Ok(());
    }
    let mut stdout = io::stdout().lock();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_select_open_scroll_and_go_back() {
        let start = Focus::default();
        let last = step(start, Key::Up, 0);
        assert_eq!((last.section, last.open), (4, false));
        let open = step(last, Key::Open, 0);
        let scrolled = step(step(open, Key::Down, 1), Key::Down, 1);
        assert_eq!((scrolled.open, scrolled.scroll), (true, 1));
        let jumped = step(scrolled, Key::Section(1), 1);
        assert_eq!((jumped.section, jumped.open, jumped.scroll), (1, true, 0));
        assert!(!step(jumped, Key::Back, 1).open);
    }
}
