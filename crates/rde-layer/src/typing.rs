//! Types into other windows, like a second keyboard.

use crate::shared;
use crate::state::Ignore;
use rustix::fs::{MemfdFlags, memfd_create};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::time::Instant;
use wayland_client::protocol::wl_keyboard::KeymapFormat;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;

/// Bit masks as the keymap in use defines them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Modifiers {
    pub depressed: u32,
    pub locked: u32,
}

pub struct VirtualKeyboard {
    keyboard: ZwpVirtualKeyboardV1,
    start: Instant,
}

/// `None` if the compositor does not allow it or there is no seat. A keymap has to be
/// set before the first key.
pub fn virtual_keyboard() -> Option<VirtualKeyboard> {
    let shared = shared();
    let state = shared.state.borrow();
    let seat = state.seat.clone().or_else(|| state.seats.seats().next())?;
    let manager = state.virtual_keyboards.as_ref()?;
    let keyboard = manager.create_virtual_keyboard(&seat, &shared.qh, Ignore);
    Some(VirtualKeyboard { keyboard, start: Instant::now() })
}

impl VirtualKeyboard {
    /// `keymap` is in the text format of xkbcommon.
    pub fn set_keymap(&self, keymap: &str) -> io::Result<()> {
        let mut file = File::from(memfd_create("rde-keymap", MemfdFlags::CLOEXEC)?);
        file.write_all(keymap.as_bytes())?;
        file.write_all(&[0])?;
        let size = keymap.len() as u32 + 1;
        self.keyboard.keymap(KeymapFormat::XkbV1 as u32, file.as_fd(), size);
        Ok(())
    }

    /// `code` is an evdev key code.
    pub fn key(&self, code: u32, pressed: bool) {
        self.keyboard.key(self.start.elapsed().as_millis() as u32, code, u32::from(pressed));
    }

    pub fn modifiers(&self, modifiers: Modifiers) {
        self.keyboard.modifiers(modifiers.depressed, 0, modifiers.locked, 0);
    }

    /// Types any text, whatever the layout of the real keyboard is.
    pub fn type_text(&self, text: &str) -> io::Result<()> {
        let (keymap, codes) = keymap_for(text);
        self.set_keymap(&keymap)?;
        self.modifiers(Modifiers::default());
        for code in codes {
            self.key(code, true);
            self.key(code, false);
        }
        Ok(())
    }
}

impl VirtualKeyboard {
    /// Presses keys by the names xkbcommon has for them, such as `F35`. Names are trusted.
    pub fn press_symbols(&self, names: &[&str]) -> io::Result<()> {
        let mut different = names.to_vec();
        different.sort_unstable();
        different.dedup();
        self.set_keymap(&keymap(different.iter().map(|name| name.to_string())))?;
        self.modifiers(Modifiers::default());
        for name in names {
            let code = different.iter().position(|d| d == name).unwrap_or_default() as u32 + 1;
            self.key(code, true);
            self.key(code, false);
        }
        Ok(())
    }
}

impl Drop for VirtualKeyboard {
    fn drop(&mut self) {
        self.keyboard.destroy();
    }
}

/// A keymap with one key for each different character, and the keys to press.
fn keymap_for(text: &str) -> (String, Vec<u32>) {
    let mut characters: Vec<char> = Vec::new();
    let mut codes = Vec::new();
    // X11 programs know key codes up to 255 only.
    for c in text.chars().filter(|c| !c.is_control()) {
        let index = characters.iter().position(|known| *known == c).unwrap_or_else(|| {
            characters.push(c);
            characters.len() - 1
        });
        if index < 240 {
            codes.push(index as u32 + 1);
        }
    }
    characters.truncate(240);
    (keymap(characters.iter().map(|c| format!("U{:04X}", *c as u32))), codes)
}

/// One key for each symbol, beginning with the evdev code 1.
fn keymap(wanted: impl Iterator<Item = String>) -> String {
    let mut names = String::new();
    let mut symbols = String::new();
    for (index, symbol) in wanted.enumerate() {
        let _ = writeln!(names, "<K{index}> = {};", index + 9);
        let _ = writeln!(symbols, "key <K{index}> {{ [ {symbol} ] }};");
    }
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes \"rde\" {{\nminimum = 8;\nmaximum = 255;\n{names}}};\n\
         xkb_types \"rde\" {{ include \"complete\" }};\n\
         xkb_compatibility \"rde\" {{ include \"complete\" }};\n\
         xkb_symbols \"rde\" {{\n{symbols}}};\n}};\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_key_per_character() {
        let (keymap, codes) = keymap_for("a€a\n😀");
        assert_eq!(codes, [1, 2, 1, 3]);
        assert!(keymap.contains("<K1> = 10;"));
        assert!(keymap.contains("key <K1> { [ U20AC ] };"));
        assert!(keymap.contains("U1F600"));
        assert_eq!(keymap_for(&"\u{4e00}".repeat(3)).1, [1, 1, 1]);
    }
}
