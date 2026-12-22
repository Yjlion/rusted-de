//! Files that were cut or copied, shared by all windows of one session through a
//! file in `$XDG_RUNTIME_DIR`.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    pub cut: bool,
    pub paths: Vec<PathBuf>,
}

fn file() -> Option<PathBuf> {
    let dir = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
    dir.is_absolute().then(|| dir.join("rde-files-clipboard"))
}

impl Shelf {
    pub fn load() -> Self {
        file().and_then(|f| fs::read(f).ok()).map(|b| Self::parse(&b)).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let file = file().ok_or(io::ErrorKind::NotFound)?;
        rde_common::config::write_atomic(&file, &self.bytes())
    }

    fn parse(bytes: &[u8]) -> Self {
        let mut parts = bytes.split(|&b| b == 0);
        let cut = parts.next() == Some(b"cut");
        let paths = parts
            .map(|p| PathBuf::from(OsString::from_vec(p.into())))
            .filter(|p: &PathBuf| Path::is_absolute(p))
            .collect();
        Self { cut, paths }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = if self.cut { b"cut".to_vec() } else { b"copy".to_vec() };
        for path in &self.paths {
            out.push(0);
            out.extend(path.as_os_str().as_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let odd = PathBuf::from(OsString::from_vec(b"/a\nb/\xff".to_vec()));
        let shelf = Shelf { cut: true, paths: vec![odd, "/c d".into()] };
        assert_eq!(Shelf::parse(&shelf.bytes()), shelf);
        assert_eq!(Shelf::parse(b""), Shelf::default());
    }
}
