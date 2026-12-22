//! The freedesktop.org trash: moving things there, listing and restoring them.

use rde_common::{time, xdg};
use std::ffi::OsString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    xdg::data_home().join("Trash")
}

/// The path of the files in the home trash, which is what the window shows.
pub fn files_dir() -> PathBuf {
    home().join("files")
}

/// Creates the trash if needed, so that an empty one can be opened.
pub fn prepare_home() -> io::Result<()> {
    prepare(&home())
}

fn encode(path: &Path) -> String {
    path.as_os_str()
        .as_bytes()
        .iter()
        .map(|&b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn decode(text: &str) -> PathBuf {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) if bytes[i] == b'%' => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    OsString::from_vec(out).into()
}

/// Topmost directory on the same file system.
fn mount_point(path: &Path) -> io::Result<PathBuf> {
    let device = fs::symlink_metadata(path)?.dev();
    let mut top = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    while let Some(parent) = top.parent() {
        if fs::metadata(parent)?.dev() != device {
            break;
        }
        top = parent;
    }
    Ok(top.into())
}

fn prepare(trash: &Path) -> io::Result<()> {
    for dir in ["files", "info"] {
        DirBuilder::new().recursive(true).mode(0o700).create(trash.join(dir))?;
    }
    Ok(())
}

/// Moves a file or folder to the trash of its own file system. Nothing is ever
/// copied: a file system without a usable trash gives an error instead.
pub fn put(path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    let trash = home();
    prepare(&trash)?;
    if fs::symlink_metadata(&path)?.dev() == fs::metadata(&trash)?.dev() {
        return put_into(&path, &trash, &path);
    }
    let top = mount_point(&path)?;
    let trash = top.join(format!(".Trash-{}", rustix::process::getuid().as_raw()));
    // Refuse a link planted by somebody else on a shared drive.
    if fs::symlink_metadata(&trash).is_ok_and(|m| m.is_symlink()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // `Unsupported` tells the window to offer deleting instead.
    prepare(&trash).map_err(|_| io::ErrorKind::Unsupported)?;
    let relative = path.strip_prefix(&top).unwrap_or(&path).to_path_buf();
    put_into(&path, &trash, &relative)
}

fn put_into(path: &Path, trash: &Path, recorded: &Path) -> io::Result<()> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let now = time::now();
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}T{:02}:{:02}:{:02}\n",
        encode(recorded),
        now.date(),
        now.hour,
        now.minute,
        now.second
    );
    for attempt in 0..10_000 {
        let mut candidate = name.to_os_string();
        if attempt > 0 {
            candidate.push(format!(".{attempt}"));
        }
        let mut info_name = candidate.clone();
        info_name.push(".trashinfo");
        let info_path = trash.join("info").join(info_name);
        // Creating the info file reserves the name.
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&info_path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            file => file?,
        };
        let target = trash.join("files").join(&candidate);
        if fs::symlink_metadata(&target).is_ok() {
            fs::remove_file(&info_path)?;
            continue;
        }
        let result = file.write_all(info.as_bytes()).and_then(|()| fs::rename(path, target));
        if result.is_err() {
            let _ = fs::remove_file(&info_path);
        }
        return result;
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn info_path(trashed: &Path) -> Option<PathBuf> {
    let mut name = trashed.file_name()?.to_os_string();
    name.push(".trashinfo");
    Some(trashed.parent()?.parent()?.join("info").join(name))
}

/// Where a file in the home trash came from.
pub fn origin(trashed: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(info_path(trashed)?).ok()?;
    let path = decode(text.lines().find_map(|l| l.strip_prefix("Path="))?);
    path.is_absolute().then_some(path)
}

pub fn restore(trashed: &Path) -> io::Result<()> {
    let origin = origin(trashed).ok_or(io::ErrorKind::NotFound)?;
    if fs::symlink_metadata(&origin).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if let Some(parent) = origin.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(trashed, origin)?;
    forget(trashed);
    Ok(())
}

/// Removes the record after its file is gone.
pub fn forget(trashed: &Path) {
    if let Some(info) = info_path(trashed) {
        let _ = fs::remove_file(info);
    }
}

/// Whether this is a trashed item itself, not something inside a trashed folder.
pub fn holds(path: &Path) -> bool {
    path.parent() == Some(&files_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_encoding() {
        let path = Path::new("/home/a b/50%/ü.txt");
        assert_eq!(encode(path), "/home/a%20b/50%25/%C3%BC.txt");
        assert_eq!(decode(&encode(path)), path);
        assert_eq!(decode("100%"), Path::new("100%"));
    }

    #[test]
    fn same_name_twice_and_back() {
        let dir = crate::test_dir("trash");
        let trash = dir.join("Trash");
        prepare(&trash).unwrap();
        for text in ["one", "two"] {
            fs::write(dir.join("f"), text).unwrap();
            put_into(&dir.join("f"), &trash, &dir.join("f")).unwrap();
        }
        assert_eq!(fs::read_to_string(trash.join("files/f")).unwrap(), "one");
        assert_eq!(fs::read_to_string(trash.join("files/f.1")).unwrap(), "two");
        assert_eq!(origin(&trash.join("files/f.1")), Some(dir.join("f")));

        restore(&trash.join("files/f.1")).unwrap();
        assert_eq!(fs::read_to_string(dir.join("f")).unwrap(), "two");
        assert!(!trash.join("info/f.1.trashinfo").exists());
        // Restoring never overwrites.
        assert!(restore(&trash.join("files/f")).is_err());
        assert!(trash.join("files/f").exists());
    }
}
