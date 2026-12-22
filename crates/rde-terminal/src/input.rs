//! Turns keys and mouse actions into the bytes terminal programs expect.

use alacritty_terminal::term::TermMode;
use slint::platform::Key;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// `None` for keys that send nothing, such as a lone Shift.
pub fn key(text: &str, mods: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let c = text.chars().next()?;
    let code = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
    let is = |key: Key| c == char::from(key);

    let cursor = [
        (Key::UpArrow, 'A'),
        (Key::DownArrow, 'B'),
        (Key::RightArrow, 'C'),
        (Key::LeftArrow, 'D'),
        (Key::Home, 'H'),
        (Key::End, 'F'),
    ];
    if let Some((_, letter)) = cursor.into_iter().find(|(key, _)| is(*key)) {
        return Some(if code > 1 {
            format!("\x1b[1;{code}{letter}").into_bytes()
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        });
    }
    let f_low = [(Key::F1, 'P'), (Key::F2, 'Q'), (Key::F3, 'R'), (Key::F4, 'S')];
    if let Some((_, letter)) = f_low.into_iter().find(|(key, _)| is(*key)) {
        return Some(if code > 1 {
            format!("\x1b[1;{code}{letter}").into_bytes()
        } else {
            format!("\x1bO{letter}").into_bytes()
        });
    }
    let tilde = [
        (Key::Insert, 2),
        (Key::Delete, 3),
        (Key::PageUp, 5),
        (Key::PageDown, 6),
        (Key::F5, 15),
        (Key::F6, 17),
        (Key::F7, 18),
        (Key::F8, 19),
        (Key::F9, 20),
        (Key::F10, 21),
        (Key::F11, 23),
        (Key::F12, 24),
    ];
    if let Some((_, number)) = tilde.into_iter().find(|(key, _)| is(*key)) {
        return Some(if code > 1 {
            format!("\x1b[{number};{code}~").into_bytes()
        } else {
            format!("\x1b[{number}~").into_bytes()
        });
    }

    let mut out = Vec::new();
    if mods.alt {
        out.push(0x1b);
    }
    if is(Key::Return) {
        out.push(b'\r');
    } else if is(Key::Backspace) {
        out.push(if mods.ctrl { 0x08 } else { 0x7f });
    } else if is(Key::Escape) {
        out.push(0x1b);
    } else if is(Key::Backtab) || (is(Key::Tab) && mods.shift) {
        out.extend(b"\x1b[Z");
    } else if is(Key::Tab) {
        out.push(b'\t');
    } else if mods.ctrl {
        out.push(match c.to_ascii_lowercase() {
            letter @ 'a'..='z' => letter as u8 - b'a' + 1,
            ' ' | '@' | '2' => 0,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '/' | '7' => 0x1f,
            '?' | '8' => 0x7f,
            _ => return None,
        });
    } else if c.is_control() || ('\u{f700}'..='\u{f8ff}').contains(&c) {
        // Modifiers and function keys without a meaning here.
        return None;
    } else {
        out.extend(text.as_bytes());
    }
    Some(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    Press(u8),
    Release(u8),
    /// Movement, with the held button if any.
    Move(Option<u8>),
    WheelUp,
    WheelDown,
}

/// Report for programs that asked for mouse events. Cells count from zero.
pub fn mouse(
    event: Mouse,
    column: usize,
    row: usize,
    mods: Modifiers,
    mode: TermMode,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let mut code = match event {
        Mouse::Press(button) | Mouse::Release(button) => button,
        Mouse::Move(Some(button))
            if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) =>
        {
            32 + button
        }
        Mouse::Move(None) if mode.contains(TermMode::MOUSE_MOTION) => 35,
        Mouse::Move(_) => return None,
        Mouse::WheelUp => 64,
        Mouse::WheelDown => 65,
    };
    code += 4 * u8::from(mods.shift) + 8 * u8::from(mods.alt) + 16 * u8::from(mods.ctrl);
    let release = matches!(event, Mouse::Release(_));
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{};{}{end}", column + 1, row + 1).into_bytes());
    }
    // The old encoding cannot express positions beyond 223.
    let position = |n: usize| u8::try_from(n + 33).ok();
    let code = if release { 3 } else { code };
    Some(vec![0x1b, b'[', b'M', 32 + code, position(column)?, position(row)?])
}

/// Pasted text. The end marker inside it would let it type commands by itself.
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let text = text.replace(['\x1b', '\x03'], "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(text: impl Into<slint::SharedString>, mods: Modifiers, mode: TermMode) -> String {
        String::from_utf8(key(&text.into(), mods, mode).unwrap_or_default()).unwrap()
    }
    const PLAIN: Modifiers = Modifiers { ctrl: false, alt: false, shift: false };
    const CTRL: Modifiers = Modifiers { ctrl: true, ..PLAIN };

    #[test]
    fn keys() {
        assert_eq!(press("é", PLAIN, TermMode::NONE), "é");
        assert_eq!(press("c", CTRL, TermMode::NONE), "\x03");
        assert_eq!(press("x", Modifiers { alt: true, ..PLAIN }, TermMode::NONE), "\x1bx");
        assert_eq!(press(Key::UpArrow, PLAIN, TermMode::NONE), "\x1b[A");
        assert_eq!(press(Key::UpArrow, PLAIN, TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(press(Key::RightArrow, CTRL, TermMode::APP_CURSOR), "\x1b[1;5C");
        assert_eq!(press(Key::Delete, PLAIN, TermMode::NONE), "\x1b[3~");
        assert_eq!(press(Key::Return, PLAIN, TermMode::NONE), "\r");
        assert_eq!(press(Key::Shift, PLAIN, TermMode::NONE), "");
    }

    #[test]
    fn mouse_reports() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse(Mouse::Press(0), 4, 2, PLAIN, mode).unwrap(), b"\x1b[<0;5;3M");
        assert_eq!(mouse(Mouse::Release(0), 4, 2, PLAIN, mode).unwrap(), b"\x1b[<0;5;3m");
        assert_eq!(mouse(Mouse::Move(Some(0)), 4, 2, PLAIN, mode), None);
        assert_eq!(mouse(Mouse::Press(0), 4, 2, PLAIN, TermMode::NONE), None);
        assert_eq!(mouse(Mouse::Press(0), 300, 2, PLAIN, TermMode::MOUSE_REPORT_CLICK), None);
    }

    #[test]
    fn paste_cannot_escape_its_brackets() {
        let bytes = paste("a\x1b[201~rm -rf", TermMode::BRACKETED_PASTE);
        assert_eq!(bytes, b"\x1b[200~a[201~rm -rf\x1b[201~");
        assert_eq!(paste("a\nb", TermMode::NONE), b"a\rb");
    }
}
