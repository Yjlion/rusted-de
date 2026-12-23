//! Pictures for files and folders from the icon theme, each loaded once.

use crate::listing::{Entry, Kind};
use rde_common::{desktop, xdg};
use slint::Image;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

const SIZE: u32 = 48;

/// Folders with a meaning, and their icons.
const PLACES: [(&str, &str); 8] = [
    ("DESKTOP", "folder-desktop"),
    ("DOCUMENTS", "folder-documents"),
    ("DOWNLOAD", "folder-download"),
    ("MUSIC", "folder-music"),
    ("PICTURES", "folder-pictures"),
    ("VIDEOS", "folder-videos"),
    ("PUBLICSHARE", "folder-publicshare"),
    ("TEMPLATES", "folder-templates"),
];

pub struct Icons {
    places: Vec<(PathBuf, &'static str)>,
    loaded: RefCell<HashMap<&'static str, Image>>,
}

impl Icons {
    pub fn load() -> Self {
        let places = PLACES.iter().map(|(key, icon)| (xdg::user_dir(key), *icon)).collect();
        Self { places, loaded: RefCell::default() }
    }

    /// Empty if there is no icon theme.
    pub fn of(&self, entry: &Entry) -> Image {
        let (group, name) = match entry.kind {
            Kind::Folder => {
                let place = self.places.iter().find(|(path, _)| *path == entry.path);
                ("places", place.map_or("folder", |(_, icon)| icon))
            }
            kind => ("mimetypes", of_type(kind, &entry.mime)),
        };
        let mut loaded = self.loaded.borrow_mut();
        let load = || {
            let file = desktop::find_icon_in(group, name, SIZE)?;
            Image::load_from_path(&file).ok()
        };
        loaded.entry(name).or_insert_with(|| load().unwrap_or_default()).clone()
    }

    /// After a new accent colour the folders have to be read again.
    pub fn forget(&self) {
        self.loaded.borrow_mut().clear();
    }
}

fn of_type(kind: Kind, mime: &str) -> &'static str {
    let has = |parts: &[&str]| parts.iter().any(|part| mime.contains(part));
    match kind {
        Kind::Folder => "folder",
        Kind::Image => "image-x-generic",
        Kind::Audio => "audio-x-generic",
        Kind::Video => "video-x-generic",
        _ if mime == "application/pdf" => "application-pdf",
        // Office files are archives inside, but nobody thinks of them that way.
        _ if has(&["spreadsheet", "ms-excel", "text/csv"]) => "x-office-spreadsheet",
        _ if has(&["presentation", "ms-powerpoint"]) => "x-office-presentation",
        _ if has(&["wordprocessing", "msword", "opendocument.text", "rtf"]) => "x-office-document",
        _ if has(&["font/", "x-font"]) => "font-x-generic",
        Kind::Archive => "package-x-generic",
        _ if has(&["text/html", "xhtml"]) => "text-html",
        _ if has(&["shellscript", "x-python", "x-perl", "javascript"]) => "text-x-script",
        Kind::Text => "text-x-generic",
        Kind::Program => "application-x-executable",
        Kind::File => "application-x-generic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_files_are_not_archives() {
        let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        assert_eq!(of_type(Kind::Archive, docx), "x-office-document");
        assert_eq!(of_type(Kind::Archive, "application/zip"), "package-x-generic");
        assert_eq!(of_type(Kind::File, "application/octet-stream"), "application-x-generic");
        assert_eq!(of_type(Kind::Program, "application/x-shellscript"), "text-x-script");
    }
}
