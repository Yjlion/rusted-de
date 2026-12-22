//! Reads and sorts a directory.

use rde_common::mime::{self, Types};
use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Folder,
    File,
    Image,
    Audio,
    Video,
    Archive,
    Text,
    Program,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    /// Shown name; `path` keeps names that are not valid UTF-8.
    pub name: String,
    pub kind: Kind,
    pub mime: String,
    pub size: u64,
    pub modified: i64,
    pub link: bool,
}

impl Entry {
    pub fn read(path: PathBuf, types: &Types) -> io::Result<Self> {
        let own = fs::symlink_metadata(&path)?;
        let link = own.is_symlink();
        // A broken link still has to be listed.
        let meta = if link { fs::metadata(&path).unwrap_or(own) } else { own };
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        let mime =
            if meta.is_dir() { mime::DIRECTORY.into() } else { types.of_name(&name).to_string() };
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64);
        Ok(Self {
            kind: kind(&mime, executable),
            size: if meta.is_dir() { 0 } else { meta.len() },
            path,
            name,
            mime,
            modified,
            link,
        })
    }

    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Folder
    }
}

fn kind(mime: &str, executable: bool) -> Kind {
    const ARCHIVES: [&str; 9] =
        ["zip", "tar", "gzip", "compressed", "xz", "7z", "rar", "bzip", "zstd"];
    match mime.split('/').next() {
        _ if mime == mime::DIRECTORY => Kind::Folder,
        Some("image") => Kind::Image,
        Some("audio") => Kind::Audio,
        Some("video") => Kind::Video,
        Some("text") => Kind::Text,
        _ if ARCHIVES.iter().any(|a| mime.contains(a)) => Kind::Archive,
        _ if executable => Kind::Program,
        _ => Kind::File,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    #[default]
    Name,
    Size,
    Modified,
}

pub fn list(dir: &Path, hidden: bool, types: &Types) -> io::Result<Vec<Entry>> {
    Ok(fs::read_dir(dir)?
        .flatten()
        .filter(|e| hidden || !e.file_name().as_encoded_bytes().starts_with(b"."))
        // Files may vanish while we read; that is not an error.
        .filter_map(|e| Entry::read(e.path(), types).ok())
        .collect())
}

pub fn sort(entries: &mut [Entry], by: Sort, descending: bool) {
    entries.sort_by(|a, b| {
        let order = match by {
            Sort::Name => Ordering::Equal,
            Sort::Size => a.size.cmp(&b.size),
            Sort::Modified => a.modified.cmp(&b.modified),
        };
        let order = order.then_with(|| natural(&a.name, &b.name));
        // Folders stay on top in both directions.
        b.is_dir().cmp(&a.is_dir()).then(if descending { order.reverse() } else { order })
    });
}

/// Compares ignoring case and numbers by value: `file9` before `file10`.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let (Some(&p), Some(&q)) = (x.peek(), y.peek()) else {
            return x.peek().is_some().cmp(&y.peek().is_some()).then_with(|| a.cmp(b));
        };
        let order = if p.is_ascii_digit() && q.is_ascii_digit() {
            let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                let mut digits = String::new();
                while let Some(d) = it.next_if(char::is_ascii_digit) {
                    digits.push(d);
                }
                let digits = digits.trim_start_matches('0').to_string();
                (digits.len(), digits)
            };
            number(&mut x).cmp(&number(&mut y))
        } else {
            x.next();
            y.next();
            p.to_lowercase().cmp(q.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut names = ["b", "file10", "File9", "a", "file09", "file"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["a", "b", "file", "File9", "file09", "file10"]);
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1500), "1.5 KB");
        assert_eq!(format_size(123_456_789), "123 MB");
    }

    #[test]
    fn kinds() {
        assert_eq!(kind("application/x-compressed-tar", false), Kind::Archive);
        assert_eq!(kind("application/x-executable", true), Kind::Program);
        assert_eq!(kind("application/pdf", false), Kind::File);
    }
}
