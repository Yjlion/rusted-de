//! `~/.config/rusted-de/config.toml`. Missing or unknown entries never stop a program.

use crate::proxy::Proxy;
use crate::xdg;
use rustix::fs::inotify;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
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
    /// Shows the network; needs NetworkManager.
    pub network_button: bool,
    /// Shows Bluetooth if the computer has it.
    pub bluetooth_button: bool,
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
            network_button: true,
            bluetooth_button: true,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Power {
    /// Minutes without a key or a movement until the screen switches off; 0: never.
    pub screen_off: u32,
    /// Ask for the password after sleeping and after the screen was off.
    pub lock: bool,
}

impl Default for Power {
    fn default() -> Self {
        Self { screen_off: 10, lock: true }
    }
}

/// The lens that the compositor draws around the pointer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Magnifier {
    /// 1.5 to 8 in steps of a half.
    pub scale: f32,
    pub width: u32,
    pub height: u32,
}

impl Magnifier {
    pub const STEP: f32 = 0.5;
    pub const LARGEST: f32 = 8.0;
}

impl Default for Magnifier {
    fn default() -> Self {
        Self { scale: 2.0, width: 480, height: 300 }
    }
}

/// Which programs show their menu bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuBar {
    pub files: bool,
    pub editor: bool,
    pub video: bool,
    pub logs: bool,
    pub terminal: bool,
    pub viewer: bool,
    pub services: bool,
}

impl Default for MenuBar {
    fn default() -> Self {
        Self {
            files: true,
            editor: true,
            video: true,
            logs: true,
            terminal: false,
            viewer: false,
            services: false,
        }
    }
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
    pub power: Power,
    pub magnifier: Magnifier,
    pub menu_bar: MenuBar,
    pub proxy: Proxy,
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
        Self::read(path).map(|(config, _)| config).unwrap_or_default()
    }

    /// Also tells whether everything in the file could be understood.
    fn read(path: &Path) -> io::Result<(Self, bool)> {
        let bytes = fs::read(path)?;
        Ok(match std::str::from_utf8(&bytes) {
            Ok(text) => Self::parse_checked(text),
            Err(error) => {
                crate::log!("ignoring unreadable config: {error}");
                (Self::default(), false)
            }
        })
    }

    pub fn parse(text: &str) -> Self {
        Self::parse_checked(text).0
    }

    /// Reads section by section, so one bad value only resets its own section.
    fn parse_checked(text: &str) -> (Self, bool) {
        let mut table: toml::Table = match text.parse() {
            Ok(table) => table,
            Err(error) => {
                crate::log!("ignoring unreadable config: {error}");
                return (Self::default(), false);
            }
        };
        let mut whole = true;
        fn take<T: Default + serde::de::DeserializeOwned>(
            table: &mut toml::Table,
            key: &str,
            whole: &mut bool,
        ) -> T {
            let Some(value) = table.remove(key) else { return T::default() };
            value.try_into().unwrap_or_else(|error| {
                crate::log!("ignoring config section {key}: {error}");
                *whole = false;
                T::default()
            })
        }
        let mut config = Self {
            language: take(&mut table, "language", &mut whole),
            appearance: take(&mut table, "appearance", &mut whole),
            panel: take(&mut table, "panel", &mut whole),
            input: take(&mut table, "input", &mut whole),
            terminal: take(&mut table, "terminal", &mut whole),
            files: take(&mut table, "files", &mut whole),
            display: take(&mut table, "display", &mut whole),
            power: take(&mut table, "power", &mut whole),
            magnifier: take(&mut table, "magnifier", &mut whole),
            menu_bar: take(&mut table, "menu_bar", &mut whole),
            proxy: take(&mut table, "proxy", &mut whole),
        };
        config.appearance.font_size = config.appearance.font_size.clamp(9, 32);
        config.terminal.font_size = config.terminal.font_size.clamp(6, 48);
        config.terminal.scrollback = config.terminal.scrollback.min(100_000);
        config.panel.height = config.panel.height.clamp(24, 96);
        config.power.screen_off = config.power.screen_off.min(24 * 60);
        let lens = &mut config.magnifier;
        let steps = (lens.scale / Magnifier::STEP).round() * Magnifier::STEP;
        // Also gets rid of "not a number".
        lens.scale = if steps >= 1.5 { steps.min(Magnifier::LARGEST) } else { 1.5 };
        lens.width = lens.width.clamp(100, 4000);
        lens.height = lens.height.clamp(100, 4000);
        (config, whole)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        if path == Path::new(Self::SYSTEM) {
            return write_atomic(path, text.as_bytes());
        }
        // The address of a proxy may have a password in it.
        write_private(path, text.as_bytes())
    }

    /// Applies one change to the file as it is now, not to a stale copy.
    pub fn update(change: impl FnOnce(&mut Self)) -> io::Result<Self> {
        Self::update_file(&Self::path(), Path::new(Self::SYSTEM), change)
    }

    /// `start` is read as long as there is no file at `path`. What we cannot understand would
    /// be lost by saving, so a file with a mistake in it is kept beside the new one.
    pub fn update_file(
        path: &Path,
        start: &Path,
        change: impl FnOnce(&mut Self),
    ) -> io::Result<Self> {
        let mut config = match Self::read(path) {
            Ok((config, whole)) => {
                if !whole {
                    let mut kept = path.as_os_str().to_owned();
                    kept.push(".broken");
                    write_atomic(Path::new(&kept), &fs::read(path)?)?;
                }
                config
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::load_from(start),
            Err(error) => return Err(error),
        };
        change(&mut config);
        config.save_to(path)?;
        Ok(config)
    }
}

/// Replaces a file so that readers see either the old or the new content.
pub fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    replace(path, content, 0o666)
}

/// The same for what is nobody else's business.
pub fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    replace(path, content, 0o600)
}

/// What `mode` allows is limited further by the umask.
fn replace(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = dir.join(name);
    let result = (|| {
        // Left behind by a crash; the rights of an old file would stay.
        let _ = fs::remove_file(&temporary);
        let mut file =
            fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&temporary)?;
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
        let lens = |scale| Config::parse(&format!("[magnifier]\nscale = {scale}")).magnifier.scale;
        assert_eq!(["2.7", "0.0", "nan", "99.0"].map(lens), [2.5, 1.5, 1.5, 8.0]);
        assert_eq!(Config::parse("= nonsense"), Config::default());
    }

    #[test]
    fn mistakes_survive_the_next_change() {
        let dir = std::env::temp_dir().join(format!("rde-config-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let (path, kept) = (dir.join("config.toml"), dir.join("config.toml.broken"));
        let start = dir.join("system.toml");
        let update = || Config::update_file(&path, &start, |c| c.panel.do_not_disturb = true);

        // No file yet: starts with the settings of the system, and keeps nothing.
        fs::write(&start, "language = \"de\"").unwrap();
        assert_eq!(update().unwrap().language, "de");
        assert_eq!(update().unwrap().language, "de");
        assert!(!kept.exists());
        for broken in [
            &b"language = \"fr\"\n[panel\nheight = 40"[..],
            b"language = \"fr\"\n[panel]\nheight = \"tall\"",
            b"language = \"\xff\"",
        ] {
            fs::write(&path, broken).unwrap();
            assert!(update().unwrap().panel.do_not_disturb);
            assert_eq!(fs::read(&kept).unwrap(), broken);
            assert!(Config::load_from(&path).panel.do_not_disturb);
        }
        // Nothing is written if the old file cannot be kept.
        fs::remove_file(&kept).unwrap();
        fs::create_dir(&kept).unwrap();
        fs::write(&path, "= nonsense").unwrap();
        assert!(update().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"= nonsense");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#c8553d"), Some([0xc8, 0x55, 0x3d]));
        assert_eq!(parse_color("#+12345"), None);
        assert_eq!(parse_color("red"), None);
    }
}
