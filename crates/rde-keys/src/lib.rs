//! What the keys of a keyboard layout produce, for keyboards on the screen.

use rde_common::labwc::xkb_environment;
use xkbcommon::xkb::{
    self, COMPILE_NO_FLAGS, CONTEXT_NO_FLAGS, Context, KEYMAP_FORMAT_TEXT_V1, Keymap, Keysym, State,
};

/// The keys that differ between layouts, as evdev codes, from the digits downwards.
const ROWS: [&[u32]; 4] = [
    &[41, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13],
    &[16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 43],
    &[30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40],
    &[86, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53],
];

const PLACEHOLDER: char = '◌';

#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// Evdev code; XKB counts from 8.
    pub code: u32,
    /// Plain, with Shift, with AltGr, with both.
    pub labels: [String; 4],
}

/// Bits of the modifiers in this keymap.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Masks {
    pub shift: u32,
    pub caps: u32,
    pub ctrl: u32,
    pub alt: u32,
    pub altgr: u32,
    pub logo: u32,
}

pub struct Layout {
    pub rows: Vec<Vec<Key>>,
    pub masks: Masks,
    keymap: Keymap,
}

impl Layout {
    /// `code` as in the configuration: `us` or `us(intl)`.
    pub fn new(code: &str) -> Option<Self> {
        let [(_, layout), (_, variant)] = xkb_environment(code);
        let context = Context::new(CONTEXT_NO_FLAGS);
        let keymap = Keymap::new_from_names(
            &context,
            "",
            "",
            layout.as_str(),
            variant.as_str(),
            Some(String::new()),
            COMPILE_NO_FLAGS,
        )?;
        let mask = |name: &str| match keymap.mod_get_index(name) {
            index if index < 32 => 1 << index,
            _ => 0,
        };
        let masks = Masks {
            shift: mask(xkb::MOD_NAME_SHIFT),
            caps: mask(xkb::MOD_NAME_CAPS),
            ctrl: mask(xkb::MOD_NAME_CTRL),
            alt: mask(xkb::MOD_NAME_ALT),
            altgr: mask("Mod5"),
            logo: mask(xkb::MOD_NAME_LOGO),
        };
        let mut state = State::new(&keymap);
        let levels = [0, masks.shift, masks.altgr, masks.shift | masks.altgr];
        let mut key = |code: u32| {
            let mut labels = levels.map(|mask| {
                state.update_mask(mask, 0, 0, 0, 0, 0);
                label(state.key_get_one_sym((code + 8).into()))
            });
            // Most layouts have nothing there; repeating the letter would say otherwise.
            if labels[2..] == labels[..2] {
                labels[2].clear();
                labels[3].clear();
            }
            Key { code, labels }
        };
        let rows = ROWS
            .iter()
            .map(|codes| codes.iter().map(|code| key(*code)).collect::<Vec<_>>())
            .map(|row| row.into_iter().filter(|k| k.labels.iter().any(|l| !l.is_empty())).collect())
            .collect();
        Some(Self { rows, masks, keymap })
    }

    pub fn keymap(&self) -> String {
        self.keymap.get_as_string(KEYMAP_FORMAT_TEXT_V1)
    }
}

fn label(sym: Keysym) -> String {
    let name = xkb::keysym_get_name(sym);
    if let Some(accent) = name.strip_prefix("dead_") {
        return match accent {
            "grave" => "`",
            "acute" => "´",
            "circumflex" => "^",
            "tilde" | "perispomeni" => "~",
            "diaeresis" => "¨",
            "cedilla" => "¸",
            "caron" => "ˇ",
            "breve" => "˘",
            "macron" => "¯",
            "abovedot" => "˙",
            "abovering" => "˚",
            "doubleacute" => "˝",
            "ogonek" => "˛",
            "belowdot" => ".",
            "stroke" => "/",
            _ => "◌",
        }
        .into();
    }
    xkb::keysym_to_utf8(sym).chars().filter(|c| *c != '\0' && !c.is_control()).collect()
}

/// Whether the label stands for an accent that waits for the next letter.
pub fn combines(label: &str) -> bool {
    let first = label.chars().next().map_or(0, u32::from);
    // Hebrew points, which have no width of their own.
    (0x0300..0x0370).contains(&first) || (0x0591..0x05c8).contains(&first) && first != 0x05be
}

/// The label as it can be shown: accents without a width need something to stand on.
pub fn shown(label: &str) -> String {
    if combines(label) { format!("{PLACEHOLDER}{label}") } else { label.into() }
}

/// The text that belongs to a shown label.
pub fn typed(shown: &str) -> &str {
    match shown.strip_prefix(PLACEHOLDER) {
        Some(accent) if !accent.is_empty() => accent,
        _ => shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(layout: &str, code: u32) -> [String; 4] {
        let layout = Layout::new(layout).unwrap();
        layout.rows.iter().flatten().find(|k| k.code == code).unwrap().labels.clone()
    }

    #[test]
    fn printed_on_the_keys() {
        assert_eq!(labels("us", 16)[..2], ["q", "Q"]);
        assert_eq!(labels("us", 16)[2], "");
        assert_eq!(labels("de", 16), ["q", "Q", "@", "Ω"]);
        assert_eq!(labels("fr", 16)[0], "a");
        assert_eq!(labels("ru", 16)[..2], ["й", "Й"]);
        assert_eq!(labels("il", 30)[0], "ש");
        assert_eq!(labels("de", 13)[0], "´");
    }

    #[test]
    fn keymap_and_masks() {
        let layout = Layout::new("de").unwrap();
        assert!(layout.keymap().starts_with("xkb_keymap"));
        assert_eq!((layout.masks.shift, layout.masks.ctrl), (1, 4));
        assert!(layout.masks.altgr != 0 && layout.masks.logo != 0);
        assert!(Layout::new("no-such-layout").is_none());
        assert!(combines("\u{5b8}") && !combines("a"));
    }

    #[test]
    fn placeholder_is_never_typed() {
        for label in ["a", "\u{5b8}", "\u{301}", "◌", " ", "\u{8}"] {
            assert_eq!(typed(&shown(label)), label);
        }
        assert_eq!(shown("\u{5b8}"), "◌\u{5b8}");
    }
}
