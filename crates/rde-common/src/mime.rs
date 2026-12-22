//! File types by name and the applications that open them.

use crate::{config::write_atomic, desktop::App, xdg};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

pub const DIRECTORY: &str = "inode/directory";
const UNKNOWN: &str = "application/octet-stream";

/// The shared MIME database's name patterns.
#[derive(Default)]
pub struct Types {
    /// Complete lower-case names.
    names: HashMap<String, String>,
    /// Suffixes including the dot, such as `.tar.gz`.
    suffixes: HashMap<String, String>,
}

impl Types {
    pub fn load() -> Self {
        let mut types = Self::default();
        // User entries come first and win.
        for dir in xdg::data_dirs() {
            if let Ok(text) = fs::read_to_string(dir.join("mime/globs2")) {
                types.add(&text);
            }
        }
        types
    }

    fn add(&mut self, globs2: &str) {
        // Lines are `weight:type:pattern`, the heaviest first.
        for line in globs2.lines().filter(|l| !l.starts_with('#')) {
            let mut parts = line.splitn(4, ':').skip(1);
            let (Some(mime), Some(pattern)) = (parts.next(), parts.next()) else { continue };
            let pattern = pattern.to_lowercase();
            let (map, key) = match pattern.strip_prefix('*') {
                Some(suffix) => (&mut self.suffixes, suffix),
                None => (&mut self.names, pattern.as_str()),
            };
            if !key.contains(['*', '?', '[']) {
                map.entry(key.into()).or_insert_with(|| mime.into());
            }
        }
    }

    pub fn of_name(&self, name: &str) -> &str {
        let name = name.to_lowercase();
        if let Some(mime) = self.names.get(&name) {
            return mime;
        }
        // The longest suffix wins: `.tar.gz` before `.gz`.
        name.char_indices()
            .filter(|(_, c)| *c == '.')
            .find_map(|(i, _)| self.suffixes.get(&name[i..]))
            .map_or(UNKNOWN, String::as_str)
    }

    /// Looks inside the file when the name says nothing.
    pub fn of_file(&self, path: &Path) -> String {
        if path.is_dir() {
            return DIRECTORY.into();
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mime = self.of_name(&name);
        if mime == UNKNOWN && looks_like_text(path) { "text/plain" } else { mime }.into()
    }
}

fn looks_like_text(path: &Path) -> bool {
    use std::io::Read;
    // Opening a FIFO or device could block or have side effects.
    if !path.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut head = Vec::new();
    let read = fs::File::open(path).and_then(|f| f.take(1024).read_to_end(&mut head));
    if read.is_err() || head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(&head) {
        Ok(_) => true,
        // A character cut off by the limit is fine.
        Err(error) => error.error_len().is_none(),
    }
}

/// `mimeapps.list` files, the most important first.
fn lists() -> Vec<PathBuf> {
    let mut files = vec![user_list(), "/etc/xdg/mimeapps.list".into()];
    files.extend(xdg::data_dirs().iter().map(|d| d.join("applications/mimeapps.list")));
    files
}

fn user_list() -> PathBuf {
    xdg::config_home().join("mimeapps.list")
}

fn default_ids(text: &str, mime: &str) -> Vec<String> {
    let mut inside = false;
    let mut ids = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Default Applications]";
        } else if inside
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == mime
        {
            ids.extend(
                value
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(|id| id.trim().trim_end_matches(".desktop").to_string()),
            );
        }
    }
    ids
}

/// Applications for a type: the default first, then the others by name.
pub fn apps_for<'a>(mime: &str, apps: &'a [App]) -> Vec<&'a App> {
    let defaults: Vec<String> = lists()
        .iter()
        .filter_map(|file| fs::read_to_string(file).ok())
        .flat_map(|text| default_ids(&text, mime))
        .collect();
    ordered(mime, apps, &defaults)
}

fn ordered<'a>(mime: &str, apps: &'a [App], defaults: &[String]) -> Vec<&'a App> {
    let mut found: Vec<&App> =
        defaults.iter().filter_map(|id| apps.iter().find(|app| &app.id == id)).collect();
    // Every text format can at least be shown as plain text.
    let text = mime.starts_with("text/").then_some("text/plain");
    for wanted in [Some(mime), text].into_iter().flatten() {
        found.extend(apps.iter().filter(|a| a.mime_types.iter().any(|m| m == wanted)));
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|app| seen.insert(&app.id));
    found
}

/// Makes an application the user's default for a type.
pub fn set_default(mime: &str, app: &str) -> io::Result<()> {
    let file = user_list();
    let text = fs::read_to_string(&file).unwrap_or_default();
    write_atomic(&file, with_default(&text, mime, app).as_bytes())
}

fn with_default(text: &str, mime: &str, app: &str) -> String {
    const GROUP: &str = "[Default Applications]";
    let entry = format!("{mime}={app}.desktop");
    let mut out: Vec<&str> = Vec::new();
    let (mut inside, mut written) = (false, false);
    for line in text.lines() {
        if line.trim().starts_with('[') {
            inside = line.trim() == GROUP;
        } else if inside && line.split('=').next().map(str::trim) == Some(mime) {
            continue;
        }
        out.push(line);
        if inside && !written && line.trim() == GROUP {
            out.push(&entry);
            written = true;
        }
    }
    if !written {
        out.extend([GROUP, &entry]);
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let mut types = Types::default();
        types.add(
            "# comment\n50:application/x-compressed-tar:*.tar.gz\n50:application/gzip:*.gz\n\
             50:text/x-makefile:makefile\n50:image/png:*.png\n40:image/other:*.png\n",
        );
        assert_eq!(types.of_name("a.b.TAR.GZ"), "application/x-compressed-tar");
        assert_eq!(types.of_name("a.gz"), "application/gzip");
        assert_eq!(types.of_name("Makefile"), "text/x-makefile");
        assert_eq!(types.of_name("x.png"), "image/png");
        assert_eq!(types.of_name("noext"), UNKNOWN);
    }

    #[test]
    fn default_application() {
        let app = |id: &str, mime: &str| App {
            id: id.into(),
            mime_types: vec![mime.into()],
            ..Default::default()
        };
        let apps = [app("a", "text/plain"), app("b", "text/html"), app("c", "image/png")];
        let ids = |defaults: &[String]| {
            ordered("text/html", &apps, defaults).iter().map(|a| a.id.clone()).collect::<Vec<_>>()
        };
        assert_eq!(ids(&[]), ["b", "a"]);
        assert_eq!(ids(&["gone".into(), "a".into()]), ["a", "b"]);
    }

    #[test]
    fn changing_the_default() {
        let old = "[Added Associations]\ntext/html=x.desktop;\n\n[Default Applications]\ntext/html=a.desktop\nimage/png=c.desktop\n";
        let new = with_default(old, "text/html", "b");
        assert_eq!(default_ids(&new, "text/html"), ["b"]);
        assert_eq!(default_ids(&new, "image/png"), ["c"]);
        assert!(new.contains("text/html=x.desktop;"));
        assert_eq!(default_ids(&with_default("", "a/b", "z"), "a/b"), ["z"]);
    }
}
