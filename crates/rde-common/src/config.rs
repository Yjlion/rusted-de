//! `~/.config/rusted-de/config.toml`. Missing or unknown entries never stop a program.

use crate::xdg;
use rustix::fs::inotify;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    #[default]
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    #[default]
    Bottom,
    Top,
}

/// What everybody sees who has not chosen a picture.
pub const WALLPAPER: &str = "/usr/share/backgrounds/rusted-de/Dusk.jpg";

/// A missing entry means the default, so "no picture" has to be written down.
mod empty_is_none {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::path::PathBuf;

    pub fn serialize<S: Serializer>(path: &Option<PathBuf>, to: S) -> Result<S::Ok, S::Error> {
        path.clone().unwrap_or_default().serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<PathBuf>, D::Error> {
        Ok(Some(PathBuf::deserialize(from)?).filter(|path| !path.as_os_str().is_empty()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
    /// `#rrggbb`
    pub accent: String,
    /// Base font size in logical pixels.
    pub font_size: u32,
    /// `#rrggbb`
    pub background: String,
    /// Picture on the background. Empty in the file: none.
    #[serde(with = "empty_is_none")]
    pub wallpaper: Option<PathBuf>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            accent: "#c8553d".into(),
            font_size: 14,
            background: "#2f4550".into(),
            wallpaper: Some(WALLPAPER.into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panel {
    pub position: Edge,
    pub height: u32,
    pub clock_24h: bool,
    pub do_not_disturb: bool,
    /// Button that shows the keyboard on the screen.
    pub keyboard_button: bool,
    /// Desktop entry ids shown as launchers next to the menu.
    pub favorites: Vec<String>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            position: Edge::Bottom,
            height: 34,
            clock_24h: true,
            do_not_disturb: false,
            keyboard_button: false,
            favorites: vec!["rde-files".into(), "rde-terminal".into()],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    /// XKB layouts, optionally with a variant: `us`, `de`, `us(intl)`.
    /// The first is active at login; Super+Space switches to the next.
    pub layouts: Vec<String>,
    pub repeat_delay: u32,
    pub repeat_rate: u32,
    /// -1.0 to 1.0
    pub pointer_speed: f32,
    pub natural_scroll: bool,
    pub tap_to_click: bool,
    pub left_handed: bool,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            layouts: vec!["us".into()],
            repeat_delay: 500,
            repeat_rate: 30,
            pointer_speed: 0.0,
            natural_scroll: false,
            tap_to_click: true,
            left_handed: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Terminal {
    pub font_size: u32,
    pub scrollback: u32,
}

impl Default for Terminal {
    fn default() -> Self {
        Self { font_size: 14, scrollback: 2000 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Files {
    pub show_hidden: bool,
    pub grid: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    /// Let the compositor use the graphics card instead of the CPU.
    pub gpu: bool,
    /// `wlr-randr` arguments applied at login, one entry per output.
    pub outputs: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Language code such as `pt_BR`; empty follows `LANG`.
    pub language: String,
    pub appearance: Appearance,
    pub panel: Panel,
    pub input: Input,
    pub terminal: Terminal,
    pub files: Files,
    pub display: Display,
}

impl Config {
    pub fn path() -> PathBuf {
        xdg::config_home().join("rusted-de/config.toml")
    }

    /// Settings of the login screen, and the starting point for new users.
    pub const SYSTEM: &str = "/etc/rusted-de/config.toml";

    pub fn load() -> Self {
        let own = Self::path();
        Self::load_from(if own.exists() { &own } else { Path::new(Self::SYSTEM) })
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else { return Self::default() };
        Self::parse(&text)
    }

    /// Reads section by section, so one bad value only resets its own section.
    pub fn parse(text: &str) -> Self {
        let mut table: toml::Table = match text.parse() {
            Ok(table) => table,
            Err(error) => {
                crate::log!("ignoring unreadable config: {error}");
                return Self::default();
            }
        };
        fn take<T: Default + serde::de::DeserializeOwned>(table: &mut toml::Table, key: &str) -> T {
            let Some(value) = table.remove(key) else { return T::default() };
            value.try_into().unwrap_or_else(|error| {
                crate::log!("ignoring config section {key}: {error}");
                T::default()
            })
        }
        let mut config = Self {
            language: take(&mut table, "language"),
            appearance: take(&mut table, "appearance"),
            panel: take(&mut table, "panel"),
            input: take(&mut table, "input"),
            terminal: take(&mut table, "terminal"),
            files: take(&mut table, "files"),
            display: take(&mut table, "display"),
        };
        config.appearance.font_size = config.appearance.font_size.clamp(9, 32);
        config.terminal.font_size = config.terminal.font_size.clamp(6, 48);
        config.terminal.scrollback = config.terminal.scrollback.min(100_000);
        config.panel.height = config.panel.height.clamp(24, 96);
        config
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        write_atomic(path, text.as_bytes())
    }

    /// Applies one change to the file as it is now, not to a stale copy.
    pub fn update(change: impl FnOnce(&mut Self)) -> io::Result<Self> {
        let mut config = Self::load();
        change(&mut config);
        config.save()?;
        Ok(config)
    }
}

/// Replaces a file so that readers see either the old or the new content.
pub fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = dir.join(name);
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(content)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Calls back from a sleeping thread whenever `name` changes inside `dir`.
pub fn watch(dir: PathBuf, name: &'static str, changed: impl Fn() + Send + 'static) {
    let run = move || -> io::Result<()> {
        fs::create_dir_all(&dir)?;
        let fd = inotify::init(inotify::CreateFlags::CLOEXEC)?;
        // Files are replaced by rename, so the directory has to be watched.
        let flags = inotify::WatchFlags::CLOSE_WRITE
            | inotify::WatchFlags::MOVED_TO
            | inotify::WatchFlags::CREATE;
        inotify::add_watch(&fd, &dir, flags)?;
        let mut buffer = [std::mem::MaybeUninit::uninit(); 4096];
        let mut reader = inotify::Reader::new(&fd, &mut buffer);
        loop {
            let event = reader.next()?;
            if event.file_name().is_some_and(|n| n.to_bytes() == name.as_bytes()) {
                changed();
            }
        }
    };
    let spawned = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
        if let Err(error) = run() {
            crate::log!("cannot watch {name}: {error}");
        }
    });
    if let Err(error) = spawned {
        crate::log!("cannot watch {name}: {error}");
    }
}

/// `#rrggbb` to its channels.
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut config = Config { language: "yi".into(), ..Config::default() };
        config.panel.position = Edge::Top;
        config.appearance.wallpaper = Some("/a b/ü.png".into());
        assert_eq!(Config::parse(&toml::to_string_pretty(&config).unwrap()), config);
    }

    #[test]
    fn no_wallpaper_is_remembered() {
        assert_eq!(Config::parse("").appearance.wallpaper, Some(WALLPAPER.into()));
        let mut config = Config::default();
        config.appearance.wallpaper = None;
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("wallpaper = \"\""));
        assert_eq!(Config::parse(&text), config);
    }

    #[test]
    fn bad_section_keeps_the_others() {
        let config = Config::parse(
            "language = \"de\"\n[panel]\nheight = \"tall\"\n[terminal]\nfont_size = 900",
        );
        assert_eq!(config.language, "de");
        assert_eq!(config.panel, Panel::default());
        assert_eq!(config.terminal.font_size, 48);
        assert_eq!(Config::parse("= nonsense"), Config::default());
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#c8553d"), Some([0xc8, 0x55, 0x3d]));
        assert_eq!(parse_color("#+12345"), None);
        assert_eq!(parse_color("red"), None);
    }
}
