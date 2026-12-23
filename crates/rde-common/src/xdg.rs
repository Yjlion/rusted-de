//! XDG base directories.

use std::env;
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

fn dir(variable: &str, fallback: &str) -> PathBuf {
    match env::var_os(variable).map(PathBuf::from) {
        Some(path) if path.is_absolute() => path,
        _ => home().join(fallback),
    }
}

pub fn config_home() -> PathBuf {
    dir("XDG_CONFIG_HOME", ".config")
}

pub fn data_home() -> PathBuf {
    dir("XDG_DATA_HOME", ".local/share")
}

/// User data directory first, then the system ones.
pub fn data_dirs() -> Vec<PathBuf> {
    let system = env::var("XDG_DATA_DIRS").unwrap_or_default();
    let system = if system.is_empty() { "/usr/local/share:/usr/share".into() } else { system };
    std::iter::once(data_home()).chain(env::split_paths(&system)).collect()
}

/// Value for `XDG_DATA_DIRS` that also covers programs installed with Flatpak.
pub fn data_dirs_with_flatpak() -> String {
    let current = env::var("XDG_DATA_DIRS").unwrap_or_default();
    with_flatpak(&current, &data_home())
}

fn with_flatpak(current: &str, data_home: &Path) -> String {
    let current = if current.is_empty() { "/usr/local/share:/usr/share" } else { current };
    let own = data_home.join("flatpak/exports/share").to_string_lossy().into_owned();
    let mut dirs = vec![own.as_str(), "/var/lib/flatpak/exports/share"];
    dirs.retain(|dir| !current.split(':').any(|known| known.trim_end_matches('/') == *dir));
    dirs.push(current);
    dirs.join(":")
}

const USER_DIRS: [(&str, &str); 6] = [
    ("DESKTOP", "Desktop"),
    ("DOCUMENTS", "Documents"),
    ("DOWNLOAD", "Downloads"),
    ("MUSIC", "Music"),
    ("PICTURES", "Pictures"),
    ("VIDEOS", "Videos"),
];

fn user_dirs_file() -> String {
    std::fs::read_to_string(config_home().join("user-dirs.dirs")).unwrap_or_default()
}

/// Folders from `user-dirs.dirs` that exist; the names there are already in the
/// user's language.
pub fn user_dirs() -> Vec<PathBuf> {
    let (text, home) = (user_dirs_file(), home());
    let mut dirs: Vec<PathBuf> =
        USER_DIRS.iter().filter_map(|(name, _)| find_user_dir(&text, name, &home)).collect();
    if dirs.is_empty() {
        dirs = USER_DIRS.iter().map(|(_, name)| home.join(name)).collect();
    }
    dirs.retain(|dir| dir.is_dir());
    dirs
}

/// One of them, such as `PICTURES`.
pub fn user_dir(name: &str) -> PathBuf {
    let home = home();
    find_user_dir(&user_dirs_file(), name, &home).unwrap_or_else(|| {
        let english = USER_DIRS.iter().find(|(key, _)| *key == name).map_or("", |(_, dir)| dir);
        home.join(english)
    })
}

fn find_user_dir(text: &str, name: &str, home: &Path) -> Option<PathBuf> {
    let line = text.lines().find_map(|line| {
        line.trim().strip_prefix("XDG_")?.strip_prefix(name)?.strip_prefix("_DIR=")
    })?;
    let value = line.trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => value.into(),
    };
    // A folder set to the home directory itself is switched off.
    (path.is_absolute() && path != home).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatpak_folders_once() {
        let home = Path::new("/home/x/.local/share");
        let dirs = with_flatpak("", home);
        assert_eq!(
            dirs,
            "/home/x/.local/share/flatpak/exports/share:/var/lib/flatpak/exports/share:\
             /usr/local/share:/usr/share"
        );
        assert_eq!(with_flatpak(&dirs, home), dirs);
    }

    #[test]
    fn user_directories() {
        let text = "# x\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\nXDG_MUSIC_DIR=\"$HOME/\"\n\
                    XDG_VIDEOS_DIR=\"/data/v\"\n";
        let find = |name| find_user_dir(text, name, Path::new("/home/x"));
        assert_eq!(find("DOWNLOAD"), Some("/home/x/Téléchargements".into()));
        assert_eq!(find("VIDEOS"), Some("/data/v".into()));
        assert_eq!(find("MUSIC"), None);
        assert_eq!(find("PICTURES"), None);
    }
}
