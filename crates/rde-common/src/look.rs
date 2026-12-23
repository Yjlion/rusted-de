//! Carries the accent colour, dark mode and icon theme over to programs that are not
//! ours: a small icon theme with coloured folders, and settings for GTK.

use crate::config::{Config, Theme, parse_color, write_atomic};
use crate::{desktop, labwc, log, xdg};
use std::path::{Path, PathBuf};
use std::{fs, io};

/// Icon theme in the home directory that holds the folders in the accent colour.
pub const ICONS: &str = "RDE-accent";

/// The colours of folders in our icon theme: front and back.
const FRONT: &str = "#c8553d";
const BACK: &str = "#a0412d";

const CSS: &str = "rde.css";
const IMPORT: &str = "@import url(\"rde.css\");";

type Color = [u8; 3];

/// Writes only what has changed, so that a normal login does not touch the disk.
pub fn apply(config: &Config) {
    let accent = parse_color(&config.appearance.accent).unwrap_or([0xc8, 0x55, 0x3d]);
    let dark = config.appearance.theme == Theme::Dark;
    if let Err(error) = icons(accent) {
        log!("cannot colour the folder icons: {error}");
    }
    let mut changed = false;
    for version in ["gtk-3.0", "gtk-4.0"] {
        match gtk(&xdg::config_home().join(version), accent, dark) {
            Ok(new) => changed |= new,
            Err(error) => log!("cannot change the settings of {version}: {error}"),
        }
    }
    // The desktop portal reads these, and Flatpak programs ask the portal.
    if changed && desktop::in_path("gsettings") {
        let scheme = if dark { "prefer-dark" } else { "default" };
        let set = |key: &str, value: &str| {
            format!("gsettings set org.gnome.desktop.interface {key} {value}")
        };
        let script = [
            set("color-scheme", scheme),
            set("accent-color", nearest(accent)),
            set("icon-theme", ICONS),
            set("cursor-theme", labwc::CURSORS),
        ];
        // Older schemas have no accent colour, so one failure must not stop the rest.
        if let Err(error) = desktop::spawn(&["sh", "-c", &script.join("; ")]) {
            log!("gsettings: {error}");
        }
    }
}

fn hex([r, g, b]: Color) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn darker(color: Color) -> Color {
    color.map(|c| (u32::from(c) * 4 / 5) as u8)
}

/// Same rule as `on-accent` in `theme.slint`.
fn on_accent(color: Color) -> &'static str {
    let high = f32::from(*color.iter().max().unwrap_or(&0));
    let low = f32::from(*color.iter().min().unwrap_or(&0));
    let light = high / 255.0 > 0.85 && (high - low) / high < 0.6;
    if light { "#1d2124" } else { "#ffffff" }
}

/// The names GNOME has for accent colours.
fn nearest(color: Color) -> &'static str {
    const NAMES: [(&str, Color); 9] = [
        ("blue", [0x35, 0x84, 0xe4]),
        ("teal", [0x21, 0x90, 0xa4]),
        ("green", [0x3a, 0x94, 0x4a]),
        ("yellow", [0xc8, 0x88, 0x00]),
        ("orange", [0xed, 0x5b, 0x00]),
        ("red", [0xe6, 0x2d, 0x42]),
        ("pink", [0xd5, 0x61, 0x99]),
        ("purple", [0x91, 0x41, 0xac]),
        ("slate", [0x6f, 0x83, 0x96]),
    ];
    let distance = |other: &Color| -> i32 {
        color.iter().zip(other).map(|(a, b)| (i32::from(*a) - i32::from(*b)).pow(2)).sum()
    };
    NAMES.iter().min_by_key(|(_, other)| distance(other)).map_or("blue", |(name, _)| name)
}

/// Returns whether the file was different.
fn write_if_new(path: &Path, content: &str) -> io::Result<bool> {
    if fs::read_to_string(path).is_ok_and(|old| old == content) {
        return Ok(false);
    }
    // Somebody may keep these files elsewhere and link to them.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.into());
    write_atomic(&target, content.as_bytes())?;
    Ok(true)
}

fn icons(accent: Color) -> io::Result<()> {
    let Some(source) = xdg::data_dirs()
        .iter()
        .map(|dir| dir.join("icons/RDE/scalable/places"))
        .find(|dir| dir.is_dir())
    else {
        return Ok(());
    };
    let theme: PathBuf = xdg::data_home().join("icons").join(ICONS);
    for entry in fs::read_dir(source)?.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if !(text.starts_with("folder") || text.starts_with("user-") && !text.contains("trash")) {
            continue;
        }
        let picture = fs::read_to_string(entry.path())?;
        let picture = picture.replace(FRONT, &hex(accent)).replace(BACK, &hex(darker(accent)));
        write_if_new(&theme.join("scalable/places").join(name), &picture)?;
    }
    write_if_new(
        &theme.join("index.theme"),
        "[Icon Theme]\nName=RDE accent\nInherits=RDE,Adwaita,hicolor\n\
         Directories=scalable/places\n\n[scalable/places]\nContext=Places\nSize=48\n\
         MinSize=16\nMaxSize=256\nType=Scalable\n",
    )?;
    Ok(())
}

fn gtk(dir: &Path, accent: Color, dark: bool) -> io::Result<bool> {
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    let mut changed = write_if_new(&dir.join(CSS), &css(accent))?;
    changed |= write_if_new(&dir.join("gtk.css"), &with_import(&read("gtk.css")))?;
    let settings = with_settings(
        &read("settings.ini"),
        &[
            ("gtk-application-prefer-dark-theme", if dark { "1" } else { "0" }),
            ("gtk-icon-theme-name", ICONS),
            ("gtk-cursor-theme-name", labwc::CURSORS),
        ],
    );
    changed |= write_if_new(&dir.join("settings.ini"), &settings)?;
    Ok(changed)
}

fn css(accent: Color) -> String {
    let (color, ink) = (hex(accent), on_accent(accent));
    format!(
        "/* Written by Rusted DE; changes here are lost. */\n\
         @define-color accent_color {color};\n\
         @define-color accent_bg_color {color};\n\
         @define-color accent_fg_color {ink};\n\
         @define-color theme_selected_bg_color {color};\n\
         @define-color theme_selected_fg_color {ink};\n\
         selection, *:selected, menuitem:hover, button.suggested-action,\n\
         switch:checked, check:checked, radio:checked, progress, highlight {{\n\
         \x20 background-color: {color};\n\
         \x20 background-image: none;\n\
         \x20 color: {ink};\n\
         }}\n"
    )
}

/// Imports have to come before everything else in a style sheet.
fn with_import(css: &str) -> String {
    if css.lines().any(|line| line.trim() == IMPORT) {
        return css.into();
    }
    format!("{IMPORT}\n{css}")
}

fn with_settings(text: &str, values: &[(&str, &str)]) -> String {
    const GROUP: &str = "[Settings]";
    let mut out: Vec<String> = Vec::new();
    let mut inside = false;
    let mut left: Vec<&(&str, &str)> = values.iter().collect();
    // New entries go to the end of the group, before the empty lines that close it.
    let finish = |out: &mut Vec<String>, left: &mut Vec<&(&str, &str)>| {
        let blank = out.iter().rev().take_while(|line| line.trim().is_empty()).count();
        let at = out.len() - blank;
        out.splice(at..at, left.drain(..).map(|(key, value)| format!("{key}={value}")));
    };
    for line in text.lines() {
        if line.trim().starts_with('[') {
            if inside {
                finish(&mut out, &mut left);
            }
            inside = line.trim() == GROUP;
        } else if inside {
            let key = line.split('=').next().unwrap_or_default().trim();
            if let Some(index) = left.iter().position(|(name, _)| *name == key) {
                let (key, value) = left.remove(index);
                out.push(format!("{key}={value}"));
                continue;
            }
        }
        out.push(line.into());
    }
    if !left.is_empty() {
        if !inside {
            out.push(GROUP.into());
        }
        finish(&mut out, &mut left);
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_colors() {
        assert_eq!(nearest([0x3b, 0x76, 0xc4]), "blue");
        assert_eq!(nearest([0x6b, 0x72, 0x78]), "slate");
        assert_eq!(nearest([0xff, 0x00, 0x20]), "red");
        assert_eq!(on_accent([0xff, 0xe0, 0x90]), "#1d2124");
        assert_eq!(on_accent([0xc8, 0x55, 0x3d]), "#ffffff");
        assert_eq!(on_accent([0, 0, 0]), "#ffffff");
    }

    #[test]
    fn foreign_settings_stay() {
        let old =
            "[Settings]\ngtk-font-name=Sans 11\ngtk-icon-theme-name = Papirus\n\n[Other]\nx=1\n";
        let values = [("gtk-icon-theme-name", "RDE"), ("gtk-cursor-theme-name", "C")];
        let new = with_settings(old, &values);
        assert_eq!(
            new,
            "[Settings]\ngtk-font-name=Sans 11\ngtk-icon-theme-name=RDE\n\
             gtk-cursor-theme-name=C\n\n[Other]\nx=1\n"
        );
        assert_eq!(with_settings(&new, &values), new);
        assert_eq!(with_settings("", &values[..1]), "[Settings]\ngtk-icon-theme-name=RDE\n");
    }

    #[test]
    fn one_import() {
        let new = with_import("window { color: red; }\n");
        assert_eq!(new, format!("{IMPORT}\nwindow {{ color: red; }}\n"));
        assert_eq!(with_import(&new), new);
    }
}
