//! Catalogues of programs, in the AppStream format.
//!
//! The XML of Flathub has over a hundred megabytes, so it is read once as a stream and
//! written to a small file, one line for each program. Even from that, descriptions stay on
//! the disk until somebody opens a program.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rde_common::config::write_atomic;
use rde_common::xdg;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Changes when the lines below do.
const VERSION: &str = "2";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// Without a `.desktop` at the end, so that both sources agree.
    pub id: String,
    /// What to install: a package of Alpine or the name of a Flatpak.
    pub package: String,
    pub name: String,
    pub summary: String,
    pub developer: String,
    pub license: String,
    pub homepage: String,
    pub icon: String,
    pub categories: Vec<String>,
    /// Only while reading the XML.
    pub description: String,
    /// Where the description starts in the index.
    pub offset: u64,
}

pub struct Index {
    file: PathBuf,
    pub entries: Vec<Entry>,
}

pub fn cache() -> PathBuf {
    let dir = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|d| d.is_absolute());
    dir.unwrap_or_else(|| xdg::home().join(".cache")).join("rusted-de/software")
}

impl Index {
    #[cfg(test)]
    pub fn for_test(entries: Vec<Entry>) -> Self {
        Self { file: PathBuf::new(), entries }
    }

    /// Reads the index, or makes it anew if the catalogue or the language changed.
    pub fn open(name: &str, catalogue: &Path, language: &str) -> io::Result<Self> {
        let file = cache().join(format!("{name}.index"));
        let meta = catalogue.metadata()?;
        let changed = meta.modified()?.duration_since(std::time::UNIX_EPOCH);
        let changed = changed.map_or(0, |d| d.as_secs());
        let header = format!("{VERSION} {language} {} {changed}", meta.len());
        if let Some(entries) = read(&file, &header) {
            return Ok(Self { file, entries });
        }
        let mut out = header.clone() + "\n";
        let reader = BufReader::new(flate2::read::MultiGzDecoder::new(File::open(catalogue)?));
        parse(reader, language, |entry| {
            let fields = [
                &entry.id,
                &entry.package,
                &entry.name,
                &entry.summary,
                &entry.developer,
                &entry.license,
                &entry.homepage,
                &entry.icon,
                &entry.categories.join(";"),
                &entry.description,
            ];
            out.push_str(&fields.map(|field| escape(field)).join("\t"));
            out.push('\n');
        })?;
        write_atomic(&file, out.as_bytes())?;
        drop(out);
        let entries = read(&file, &header).ok_or(io::ErrorKind::InvalidData)?;
        Ok(Self { file, entries })
    }

    pub fn description(&self, entry: &Entry) -> String {
        let read = || -> io::Result<String> {
            let mut file = BufReader::new(File::open(&self.file)?);
            file.seek(SeekFrom::Start(entry.offset))?;
            let mut line = String::new();
            file.take(100_000).read_line(&mut line)?;
            Ok(unescape(line.trim_end_matches('\n')))
        };
        read().unwrap_or_default()
    }
}

fn read(file: &Path, header: &str) -> Option<Vec<Entry>> {
    let mut reader = BufReader::new(File::open(file).ok()?);
    let mut line = String::new();
    let mut offset = reader.read_line(&mut line).ok()? as u64;
    if line.trim_end() != header {
        return None;
    }
    let mut entries = Vec::new();
    loop {
        line.clear();
        let length = reader.read_line(&mut line).ok()?;
        if length == 0 {
            return Some(entries);
        }
        let description = line.rfind('\t')? + 1;
        let fields: Vec<String> = line[..description - 1].split('\t').map(unescape).collect();
        let [id, package, name, summary, developer, license, homepage, icon, categories] =
            <[String; 9]>::try_from(fields).ok()?;
        entries.push(Entry {
            id,
            package,
            name,
            summary,
            developer,
            license,
            homepage,
            icon,
            categories: categories.split(';').filter(|c| !c.is_empty()).map(String::from).collect(),
            description: String::new(),
            offset: offset + description as u64,
        });
        offset += length as u64;
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', " ")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// How well `xml:lang` fits: 0 not at all, 1 the original, 2 the language, 3 the variant.
fn rank(tag: Option<&str>, language: &str) -> u8 {
    let Some(tag) = tag else { return 1 };
    let tag = tag.replace('-', "_");
    if tag == language {
        3
    } else if Some(tag.as_str()) == language.split('_').next() {
        2
    } else {
        0
    }
}

fn attribute(tag: &BytesStart, name: &str) -> Option<String> {
    let value = tag.try_get_attribute(name).ok()??;
    Some(String::from_utf8_lossy(&value.value).into_owned())
}

/// A text of the entry, with how well its language fits.
#[derive(Default)]
struct Best(u8, String);

impl Best {
    fn offer(&mut self, rank: u8, text: String) {
        if rank > self.0 {
            *self = Self(rank, text);
        }
    }
}

/// Calls `found` with every program that has a window.
pub fn parse(reader: impl BufRead, language: &str, mut found: impl FnMut(Entry)) -> io::Result<()> {
    let mut reader = Reader::from_reader(reader);
    let mut buffer = Vec::new();
    // Names of the open elements below <component>.
    let mut path: Vec<String> = Vec::new();
    let mut inside = false;
    let mut entry = Entry::default();
    let [mut name, mut summary, mut developer, mut description] =
        std::array::from_fn(|_| Best::default());
    let mut text = String::new();
    // Of the element, and of the description around it.
    let mut fits = 1;
    let mut around = 1;
    let mut wanted = true;
    loop {
        buffer.clear();
        match reader.read_event_into(&mut buffer).map_err(io::Error::other)? {
            Event::Eof => return Ok(()),
            Event::Start(tag) => {
                let element = String::from_utf8_lossy(tag.local_name().as_ref()).into_owned();
                if element == "component" && !inside {
                    let kind = attribute(&tag, "type").unwrap_or_default();
                    inside = kind == "desktop-application" || kind == "desktop";
                    entry = Entry::default();
                    [name, summary, developer, description] =
                        std::array::from_fn(|_| Best::default());
                    path.clear();
                    continue;
                }
                if !inside {
                    continue;
                }
                fits = rank(attribute(&tag, "xml:lang").as_deref(), language);
                wanted = match element.as_str() {
                    "description" if path.is_empty() => {
                        around = fits;
                        text.clear();
                        true
                    }
                    "icon" => {
                        attribute(&tag, "type").as_deref() == Some("cached")
                            && attribute(&tag, "width").is_none_or(|w| w == "64")
                    }
                    "url" => attribute(&tag, "type").as_deref() == Some("homepage"),
                    "bundle" => attribute(&tag, "type").as_deref() == Some("flatpak"),
                    _ => true,
                };
                let block = path.first().is_some_and(|p| p == "description");
                if !block {
                    text.clear();
                } else if fits > 0 && around > 0 {
                    // Some catalogues mark the language of each paragraph.
                    match element.as_str() {
                        "p" => text.push('\n'),
                        "li" => text.push_str("\n• "),
                        _ => {}
                    }
                }
                path.push(element);
            }
            Event::Text(part) if inside => {
                let part = part.decode().map_err(io::Error::other)?;
                push(&mut text, &part, &path, fits);
            }
            Event::CData(part) if inside => {
                push(&mut text, &String::from_utf8_lossy(&part), &path, fits);
            }
            Event::GeneralRef(part) if inside => {
                let name = part.decode().map_err(io::Error::other)?;
                let resolved = match part.resolve_char_ref().ok().flatten() {
                    Some(c) => c.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(&name)
                        .unwrap_or_default()
                        .to_string(),
                };
                push(&mut text, &resolved, &path, fits);
            }
            Event::End(_) if inside => {
                let Some(element) = path.pop() else {
                    // </component>
                    inside = false;
                    entry.id = entry.id.trim_end_matches(".desktop").into();
                    entry.name = std::mem::take(&mut name.1);
                    entry.summary = std::mem::take(&mut summary.1);
                    entry.developer = std::mem::take(&mut developer.1);
                    entry.description = std::mem::take(&mut description.1);
                    if !(entry.package.is_empty() || entry.name.is_empty()) {
                        found(std::mem::take(&mut entry));
                    }
                    continue;
                };
                let parent = path.first().map(String::as_str);
                let tidy = || text.split_whitespace().collect::<Vec<_>>().join(" ");
                match (parent, element.as_str()) {
                    (None, "id") => entry.id = tidy(),
                    (None, "pkgname") => entry.package = tidy(),
                    (None, "bundle") if wanted => {
                        // app/org.gimp.GIMP/x86_64/stable
                        entry.package = text.split('/').nth(1).unwrap_or_default().trim().into();
                    }
                    (None, "name") => name.offer(fits, tidy()),
                    (None, "summary") => summary.offer(fits, tidy()),
                    (None, "developer_name") | (Some("developer"), "name") => {
                        developer.offer(fits, tidy());
                    }
                    (None, "project_license") => entry.license = tidy(),
                    (None, "url") if wanted => entry.homepage = tidy(),
                    (None, "icon") if wanted && entry.icon.is_empty() => entry.icon = tidy(),
                    (Some("categories"), "category") => entry.categories.push(tidy()),
                    (None, "description") => {
                        let lines = text
                            .lines()
                            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "));
                        let lines: Vec<String> = lines.filter(|line| !line.is_empty()).collect();
                        description.offer(around, lines.join("\n"));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn push(text: &mut String, part: &str, path: &[String], fits: u8) {
    if path.first().is_some_and(|p| p == "description") {
        // Line breaks of the source mean nothing; ours stand between paragraphs.
        if fits > 0 {
            text.push_str(&part.replace(['\n', '\r'], " "));
        }
    } else {
        text.push_str(part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<components version="0.16" origin="x">
<component type="desktop-application">
  <id>org.x.Draw.desktop</id>
  <pkgname>draw</pkgname>
  <name>Draw &amp; Paint</name>
  <name xml:lang="pt">Desenhar</name>
  <name xml:lang="pt-BR">Desenhar BR</name>
  <name xml:lang="de">Malen</name>
  <summary>Make
     pictures</summary>
  <developer id="x"><name>X</name></developer>
  <description>
    <p>One
       line.</p>
    <ul><li>First</li><li>Second &lt;b&gt;</li></ul>
  </description>
  <description xml:lang="de"><p>Eine Zeile.</p></description>
  <releases><release version="1"><description><p>News</p></description></release></releases>
  <icon type="cached" width="128" height="128">big.png</icon>
  <icon type="cached" width="64" height="64">small.png</icon>
  <url type="bugtracker">https://bugs</url>
  <url type="homepage">https://home</url>
  <categories><category>Graphics</category><category>2DGraphics</category></categories>
  <screenshots><screenshot><caption>c</caption></screenshot></screenshots>
</component>
<component type="addon"><id>a</id><pkgname>addon</pkgname><name>Addon</name></component>
<component type="desktop">
  <id>org.y.Play</id>
  <name>Play</name>
  <summary>s</summary>
  <bundle type="flatpak" runtime="r">app/org.y.Play/x86_64/stable</bundle>
</component>
</components>"#;

    fn entries(language: &str) -> Vec<Entry> {
        let mut entries = Vec::new();
        parse(XML.as_bytes(), language, |entry| entries.push(entry)).unwrap();
        entries
    }

    #[test]
    fn programs() {
        let all = entries("en");
        assert_eq!(all.len(), 2);
        let draw = &all[0];
        assert_eq!((draw.id.as_str(), draw.package.as_str()), ("org.x.Draw", "draw"));
        assert_eq!((draw.name.as_str(), draw.summary.as_str()), ("Draw & Paint", "Make pictures"));
        assert_eq!(draw.description, "One line.\n• First\n• Second <b>");
        assert_eq!((draw.icon.as_str(), draw.homepage.as_str()), ("small.png", "https://home"));
        assert_eq!((draw.developer.as_str(), draw.categories.len()), ("X", 2));
        assert_eq!(all[1].package, "org.y.Play");
    }

    #[test]
    fn languages() {
        assert_eq!(entries("pt_BR")[0].name, "Desenhar BR");
        assert_eq!(entries("de")[0].name, "Malen");
        assert_eq!(entries("de")[0].description, "Eine Zeile.");
        assert_eq!(entries("de")[0].summary, "Make pictures");
        assert_eq!(entries("ru")[0].name, "Draw & Paint");
    }

    #[test]
    fn broken_catalogues() {
        assert!(
            parse(&b"<components><component type=\"desktop\"><id>a</b>"[..], "en", |_| {}).is_err()
        );
        parse(&b""[..], "en", |_| panic!()).unwrap();
    }

    #[test]
    fn lines() {
        let text = "a\\b\nc";
        assert_eq!(unescape(&escape(text)), text);
        assert!(!escape("a\tb\n").contains(['\t', '\n']));
    }
}
