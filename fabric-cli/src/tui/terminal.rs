//! Raw mode, size and key input for the controlling terminal.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::stdio::{stdin, stdout};
use rustix::termios::{
    OptionalActions, OutputModes, SpecialCodeIndex, Termios, tcgetattr, tcgetwinsize, tcsetattr,
};
use std::io::{self, Write};
use std::time::Duration;

/// Alternate screen, hidden cursor, no line wrap.
const ENTER: &str = "\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[0m\x1b[2J";
const LEAVE: &str = "\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l";

/// Columns and rows of the terminal on stdout (`TIOCGWINSZ`).
pub(super) fn size() -> Option<(usize, usize)> {
    let size = tcgetwinsize(stdout()).ok()?;
    (size.ws_col > 0 && size.ws_row > 0)
        .then(|| (usize::from(size.ws_col), usize::from(size.ws_row)))
}

/// Raw mode for the life of the value. Dropping it restores the terminal.
pub(super) struct RawTerminal {
    saved: Termios,
}

impl RawTerminal {
    pub(super) fn enter() -> io::Result<Self> {
        let saved = tcgetattr(stdin())?;
        let mut raw = saved.clone();
        raw.make_raw();
        // Keep newline translation, so a stray `\n` can't stair-step the screen.
        raw.output_modes |= OutputModes::OPOST | OutputModes::ONLCR;
        raw.special_codes[SpecialCodeIndex::VMIN] = 0;
        raw.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(stdin(), OptionalActions::Flush, &raw)?;
        let terminal = Self { saved };
        let mut out = io::stdout().lock();
        out.write_all(ENTER.as_bytes())?;
        out.flush()?;
        Ok(terminal)
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(LEAVE.as_bytes());
        let _ = out.flush();
        let _ = tcsetattr(stdin(), OptionalActions::Flush, &self.saved);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    Quit,
    Back,
    Open,
    Up,
    Down,
    Section(usize),
}

/// Waits up to `timeout` for keys. An error means the terminal is gone.
pub(super) fn read_keys(timeout: Duration) -> io::Result<Vec<Key>> {
    let stdin = stdin();
    let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
    let wait = Timespec {
        tv_sec: timeout.as_secs() as i64,
        tv_nsec: i64::from(timeout.subsec_nanos()),
    };
    match poll(&mut fds, Some(&wait)) {
        Ok(0) | Err(rustix::io::Errno::INTR) => return Ok(Vec::new()),
        Ok(_) => {}
        Err(error) => return Err(error.into()),
    }
    let mut buffer = [0_u8; 64];
    match rustix::io::read(stdin, &mut buffer) {
        // Readable with nothing to read means the other end hung up.
        Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(n) => Ok(parse_keys(&buffer[..n])),
        Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

fn parse_keys(mut bytes: &[u8]) -> Vec<Key> {
    const CTRL_C: u8 = 3;
    const BACKSPACE: u8 = 0x7f;
    let mut keys = Vec::new();
    while let Some((&first, rest)) = bytes.split_first() {
        bytes = rest;
        let key = match first {
            b'q' | b'Q' | CTRL_C => Key::Quit,
            b'j' => Key::Down,
            b'k' => Key::Up,
            b'\r' | b'\n' => Key::Open,
            b'0' | b'b' | BACKSPACE => Key::Back,
            b'1'..=b'5' => Key::Section(usize::from(first - b'1')),
            0x1b => match rest {
                [b'[' | b'O', tail @ ..] => {
                    // Skip the whole sequence, whatever its parameters are.
                    let end = tail.iter().position(|b| (0x40..=0x7e).contains(b));
                    bytes = end.map_or(&[][..], |end| &tail[end + 1..]);
                    match tail {
                        [b'A', ..] => Key::Up,
                        [b'B', ..] => Key::Down,
                        _ => continue,
                    }
                }
                _ => Key::Back,
            },
            _ => continue,
        };
        keys.push(key);
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_split_and_unknown_sequences_are_skipped() {
        assert_eq!(
            parse_keys(b"j\x1b[A\x1b[5~\x1bOB3\rz"),
            [Key::Down, Key::Up, Key::Down, Key::Section(2), Key::Open]
        );
        assert_eq!(parse_keys(b"\x1b"), [Key::Back]);
        assert_eq!(parse_keys(b"\x03"), [Key::Quit]);
    }
}
