//! XDG base directories.

use std::env;
use std::path::PathBuf;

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
