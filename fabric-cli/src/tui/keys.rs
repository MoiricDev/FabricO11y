#![forbid(unsafe_code)]
//! Turns terminal input bytes into keys.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    Interrupt,
    /// The terminal gained or lost focus.
    Focus(bool),
}

/// Reads every key in `bytes`. Unknown escape sequences are dropped whole, so a stray function key
/// never types its tail into the terminal window.
#[must_use]
pub fn parse(bytes: &[u8]) -> Vec<Key> {
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars().peekable();
    let mut keys = Vec::new();
    while let Some(c) = chars.next() {
        let key = match c {
            '\u{1b}' if chars.next_if(|n| matches!(n, '[' | 'O')).is_some() => {
                let last = chars.by_ref().find(|c| matches!(c, '@'..='~'));
                match last {
                    Some('A') => Key::Up,
                    Some('B') => Key::Down,
                    Some('C') => Key::Right,
                    Some('D') => Key::Left,
                    Some('I') => Key::Focus(true),
                    Some('O') => Key::Focus(false),
                    _ => continue,
                }
            }
            '\u{1b}' => Key::Esc,
            '\r' | '\n' => Key::Enter,
            '\u{7f}' | '\u{8}' => Key::Backspace,
            '\u{3}' => Key::Interrupt,
            c if c.is_control() || c == char::REPLACEMENT_CHARACTER => continue,
            c => Key::Char(c),
        };
        keys.push(key);
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_pastes_and_escape_sequences_are_told_apart() {
        for (bytes, expected) in [
            (&b"\x1b"[..], vec![Key::Esc]),
            (b"\x1b[A\x1bOD", vec![Key::Up, Key::Left]),
            (b"\x1b[I\x1b[O", vec![Key::Focus(true), Key::Focus(false)]),
            (b"\x1b[15~q", vec![Key::Char('q')]),
            (
                "gp\u{e9}\r".as_bytes(),
                vec![
                    Key::Char('g'),
                    Key::Char('p'),
                    Key::Char('\u{e9}'),
                    Key::Enter,
                ],
            ),
            (b"\x7f\x03\x01", vec![Key::Backspace, Key::Interrupt]),
        ] {
            assert_eq!(parse(bytes), expected);
        }
    }
}
