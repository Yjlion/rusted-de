//! Text editor for UTF-8 files.

use crate::{
    Chooser, EditorAction as Action, EditorNote as Note, EditorWindow, chooser, common, themed,
};
use rde_common::config::{self, Config};
use rde_common::{keys, log, xdg};
use slint::{CloseRequestResponse, ComponentHandle, Global, SharedString};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

/// Slint lays out the whole text again after every key. With 100 KB that took a tenth of a
/// second and 43 MB of memory on a computer of today, and it grows with the size.
const LIMIT: u64 = 200_000;
const UNDO_STEPS: usize = 20;

/// What a file looked like when we read or wrote it.
type Stamp = Option<(SystemTime, u64)>;

#[derive(Clone, Default)]
struct Document {
    path: Option<PathBuf>,
    crlf: bool,
    /// Byte order mark at the start, which some Windows programs want back.
    bom: bool,
    stamp: Stamp,
    /// The text as it is in the file, to know when there is nothing to save.
    saved: SharedString,
}

#[derive(Debug, PartialEq)]
enum Unreadable {
    TooLarge,
    NotText,
    Io(io::ErrorKind),
}

fn stamp(path: &Path) -> Stamp {
    let meta = path.metadata().ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl Document {
    fn read(path: &Path) -> Result<Self, Unreadable> {
        let error = |error: io::Error| Unreadable::Io(error.kind());
        let meta = path.metadata().map_err(error)?;
        if !meta.is_file() {
            return Err(Unreadable::NotText);
        }
        if meta.len() > LIMIT {
            return Err(Unreadable::TooLarge);
        }
        let stamp = stamp(path);
        let mut bytes = Vec::new();
        // Files may grow while they are read.
        File::open(path).map_err(error)?.take(LIMIT + 1).read_to_end(&mut bytes).map_err(error)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Unreadable::TooLarge);
        }
        let text = String::from_utf8(bytes).map_err(|_| Unreadable::NotText)?;
        if text.contains('\0') {
            return Err(Unreadable::NotText);
        }
        let (bom, text) = match text.strip_prefix('\u{feff}') {
            Some(rest) => (true, rest),
            None => (false, text.as_str()),
        };
        // Only if every line ends that way, or saving would change the others.
        let ends = text.matches('\n').count();
        let crlf = ends > 0 && text.matches("\r\n").count() == ends;
        let text = if crlf { text.replace("\r\n", "\n") } else { text.into() };
        Ok(Self { path: Some(path.into()), crlf, bom, stamp, saved: text.into() })
    }

    fn bytes(&self, text: &str) -> Vec<u8> {
        let mut out = String::with_capacity(text.len() + 3);
        if self.bom {
            out.push('\u{feff}');
        }
        if self.crlf {
            out.push_str(&text.replace('\n', "\r\n"))
        } else {
            out.push_str(text)
        }
        out.into_bytes()
    }
}

/// Replaces the file in one step where that keeps its owner, links and permissions, and
/// writes into it otherwise.
fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    // The link stays a link; what it points to changes.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.into());
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = dir.join(name);
    let old = match path.metadata() {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if old.is_some() {
        // Replacing would also work on files we may not write to, which is not what the
        // person who set that wanted.
        File::options().write(true).open(path)?;
    }
    let ours = rustix::process::geteuid().as_raw();
    let replaceable = old.as_ref().is_none_or(|meta| meta.uid() == ours && meta.nlink() == 1);
    if replaceable
        && let Ok(mut file) = File::options().write(true).create_new(true).open(&temporary)
    {
        let result = (|| {
            file.write_all(content)?;
            if let Some(meta) = &old {
                file.set_permissions(meta.permissions())?;
            }
            file.sync_all()?;
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    let mut file = File::options().write(true).create(true).truncate(true).open(path)?;
    file.write_all(content)?;
    file.sync_all()
}

/// Places where `query` occurs, whatever the case of its letters.
fn matches(text: &str, query: &str) -> Vec<Range<usize>> {
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let query: Vec<char> = query.chars().map(fold).collect();
    let Some(first) = query.first() else { return Vec::new() };
    let mut found = Vec::new();
    let mut end = 0;
    for (start, c) in text.char_indices() {
        if start < end || fold(c) != *first {
            continue;
        }
        let mut rest = text[start..].char_indices();
        if query.iter().all(|q| rest.next().is_some_and(|(_, c)| fold(c) == *q)) {
            end = start + rest.offset();
            found.push(start..end);
        }
    }
    found
}

/// Line and column of a cursor, both from 1.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = text.get(..offset).unwrap_or(text);
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (before.matches('\n').count() + 1, before[line_start..].chars().count() + 1)
}

/// What happens once the question about unsaved changes is answered.
#[derive(Clone, PartialEq)]
enum Next {
    Close,
    New,
    Open,
}

struct Undo {
    before: SharedString,
    after: SharedString,
    cursor: usize,
}

struct App {
    window: EditorWindow,
    document: RefCell<Document>,
    next: RefCell<Option<Next>>,
    /// Changes the text field cannot undo by itself.
    undo: RefCell<Vec<Undo>>,
    /// The user has seen that the file changed on disk.
    warned: Cell<bool>,
    watched: RefCell<Vec<PathBuf>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

pub fn run(arguments: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let window = EditorWindow::new()?;
    slint::set_xdg_app_id("rde-editor")?;
    let config = Config::load();
    themed!(&window, &config);
    window.set_menu_bar(config.menu_bar.editor);
    let app = Rc::new(App {
        window,
        document: RefCell::default(),
        next: RefCell::default(),
        undo: RefCell::default(),
        warned: Cell::new(false),
        watched: RefCell::default(),
    });
    APP.set(Some(app.clone()));
    app.connect();
    if let Some(argument) = arguments.first() {
        app.load(&common::path_argument(argument));
    }
    app.show_document();
    common::on_settings(|config| {
        with(|app| {
            themed!(&app.window, &config);
            app.window.set_menu_bar(config.menu_bar.editor);
        })
    });
    Ok(app.window.run()?)
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_act(|action| with(|app| app.act(action)));
        window.on_menu_bar_switched(|shown| common::save_settings(|c| c.menu_bar.editor = shown));
        window.on_quit(|| with(|app| common::close(&app.window)));
        window.on_edited(|| with(App::edited));
        window.on_moved(|offset| {
            with(|app| {
                let (line, column) = position(&app.window.get_text(), offset.max(0) as usize);
                app.window.set_line(line as i32);
                app.window.set_column(column as i32);
            })
        });
        window.on_tab(|| with(App::tab));
        window.on_count(|query| {
            with(|app| {
                let count = matches(&app.window.get_text(), &query).len();
                app.window.set_matches(count as i32);
            })
        });
        window.on_find(|query, back| {
            with(|app| {
                app.find(&query, back);
            })
        });
        window.on_replace(|query, with_| with(|app| app.replace(&query, &with_)));
        window.on_replace_all(|query, with_| with(|app| app.replace_all(&query, &with_)));
        window.on_key(|text, shift| {
            let action = match (keys::latin(&text).as_str(), shift) {
                ("s", false) => Action::Save,
                ("s", true) => Action::SaveAs,
                ("n", false) => Action::New,
                ("o", false) => Action::Open,
                ("f" | "h", false) => Action::Find,
                ("z", false) => Action::Undo,
                ("z", true) | ("y", false) => Action::Redo,
                ("+" | "=", _) => Action::Larger,
                ("-", _) => Action::Smaller,
                ("0", _) => Action::NormalSize,
                _ => return false,
            };
            with(|app| app.act(action));
            true
        });
        window.on_answered(|answer| {
            with(|app| {
                app.window.set_asking(false);
                match answer {
                    0 => app.save(),
                    1 => app.go_on(),
                    _ => *app.next.borrow_mut() = None,
                }
                app.window.invoke_focus_text();
            })
        });
        window.window().on_close_requested(|| {
            let mut response = CloseRequestResponse::HideWindow;
            with(|app| {
                if app.window.get_modified() {
                    app.ask_before(Next::Close);
                    response = CloseRequestResponse::KeepWindowShown;
                }
            });
            response
        });
    }

    fn act(&self, action: Action) {
        let window = &self.window;
        match action {
            Action::New => self.ask_before(Next::New),
            Action::Open => self.ask_before(Next::Open),
            Action::Save => self.save(),
            Action::SaveAs => self.save_as(),
            Action::Find => {
                window.invoke_show_find();
                window.set_matches(-1);
            }
            Action::Undo => {
                let step = {
                    let mut undo = self.undo.borrow_mut();
                    match undo.last() {
                        Some(step) if step.after == window.get_text() => undo.pop(),
                        _ => None,
                    }
                };
                match step {
                    Some(step) => {
                        window.set_text(step.before);
                        window.invoke_select(step.cursor as i32, step.cursor as i32);
                        self.edited();
                    }
                    None => window.invoke_undo(),
                }
            }
            Action::Redo => window.invoke_redo(),
            Action::Cut => window.invoke_cut(),
            Action::Copy => window.invoke_copy(),
            Action::Paste => window.invoke_paste(),
            Action::SelectAll => window.invoke_select_all(),
            Action::Larger => window.set_zoom((window.get_zoom() + 0.1).min(4.0)),
            Action::Smaller => window.set_zoom((window.get_zoom() - 0.1).max(0.5)),
            Action::NormalSize => window.set_zoom(1.0),
            Action::Wrap => window.set_wrap(!window.get_wrap()),
            Action::Reload => {
                let path = self.document.borrow().path.clone();
                if let Some(path) = path {
                    self.load(&path);
                    self.show_document();
                }
            }
        }
    }

    fn edited(&self) {
        let text = self.window.get_text();
        self.window.set_modified(text != self.document.borrow().saved);
        if self.window.get_finding() {
            self.window.set_matches(-1);
        }
    }

    // --- Files ---

    fn ask_before(&self, next: Next) {
        *self.next.borrow_mut() = Some(next);
        if self.window.get_modified() {
            self.window.set_asking(true);
        } else {
            self.go_on();
        }
    }

    fn go_on(&self) {
        let next = self.next.borrow_mut().take();
        match next {
            Some(Next::Close) => {
                let _ = self.window.hide();
            }
            Some(Next::New) => {
                *self.document.borrow_mut() = Document::default();
                self.note(Note::None, "");
                self.show_document();
            }
            Some(Next::Open) => {
                chooser::open(
                    self.chooser(),
                    &self.dir(),
                    None,
                    |_| true,
                    |path| {
                        with(|app| {
                            if app.load(&path) {
                                app.show_document();
                            }
                            app.window.invoke_focus_text();
                        })
                    },
                );
            }
            None => {}
        }
    }

    fn chooser(&self) -> slint::Weak<Chooser<'static>> {
        Global::<EditorWindow>::as_weak(&self.window.global::<Chooser>())
    }

    fn dir(&self) -> PathBuf {
        let document = self.document.borrow();
        let dir = document.path.as_deref().and_then(Path::parent);
        dir.map_or_else(|| xdg::user_dir("DOCUMENTS"), Path::to_path_buf)
    }

    fn note(&self, note: Note, detail: &str) {
        self.window.set_note(note);
        self.window.set_detail(detail.into());
    }

    fn load(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.note(Note::None, "");
        let document = match Document::read(path) {
            Ok(document) => document,
            // `rde-editor new.txt` starts a file with that name.
            Err(Unreadable::Io(io::ErrorKind::NotFound)) => {
                Document { path: Some(path.into()), ..Default::default() }
            }
            Err(problem) => {
                match problem {
                    Unreadable::TooLarge => {
                        self.note(Note::TooLarge, &format!("{} KB", LIMIT / 1000));
                    }
                    Unreadable::NotText => self.note(Note::NotText, &name),
                    Unreadable::Io(io::ErrorKind::PermissionDenied) => self.note(Note::Denied, ""),
                    Unreadable::Io(kind) => self.note(Note::Failed, &kind.to_string()),
                }
                return false;
            }
        };
        let access = rustix::fs::access(path, rustix::fs::Access::WRITE_OK);
        if document.stamp.is_some() && access.is_err() {
            self.note(Note::ReadOnly, "");
        }
        *self.document.borrow_mut() = document;
        self.watch(path);
        true
    }

    /// Fills the window from the document.
    fn show_document(&self) {
        let document = self.document.borrow().clone();
        self.undo.borrow_mut().clear();
        self.warned.set(false);
        self.window.set_text(document.saved.clone());
        self.window.invoke_select(0, 0);
        self.window.invoke_to_top();
        self.show_state();
    }

    fn show_state(&self) {
        let document = self.document.borrow();
        let name = document.path.as_ref().and_then(|path| path.file_name());
        self.window.set_name(name.unwrap_or_default().to_string_lossy().as_ref().into());
        self.window.set_ending(if document.crlf { "Windows (CRLF)".into() } else { "".into() });
        self.window.set_modified(self.window.get_text() != document.saved);
    }

    fn save(&self) {
        let path = self.document.borrow().path.clone();
        match path {
            Some(path) => {
                // One warning; saving again means it.
                let known = self.document.borrow().stamp;
                if stamp(&path) != known && known.is_some() && !self.warned.replace(true) {
                    self.note(Note::Changed, "");
                    *self.next.borrow_mut() = None;
                } else {
                    self.save_to(path);
                }
            }
            None => self.save_as(),
        }
    }

    fn save_as(&self) {
        let name = self.window.get_name();
        chooser::open(
            self.chooser(),
            &self.dir(),
            Some(&name),
            |_| true,
            |path| {
                with(|app| {
                    app.save_to(path);
                    app.window.invoke_focus_text();
                })
            },
        );
    }

    fn save_to(&self, path: PathBuf) {
        let text = self.window.get_text();
        let bytes = self.document.borrow().bytes(&text);
        if let Err(error) = write(&path, &bytes) {
            log!("cannot save: {error}");
            // Nothing is lost while the window stays open.
            *self.next.borrow_mut() = None;
            match error.kind() {
                io::ErrorKind::PermissionDenied => self.note(Note::Denied, ""),
                _ => self.note(Note::Failed, &error.to_string()),
            }
            return;
        }
        {
            let mut document = self.document.borrow_mut();
            document.stamp = stamp(&path);
            document.saved = text;
            document.path = Some(path.clone());
        }
        self.warned.set(false);
        self.note(Note::None, "");
        self.show_state();
        self.watch(&path);
        self.go_on();
    }

    /// Tells when another program changes the file. One sleeping thread per file.
    fn watch(&self, path: &Path) {
        let mut watched = self.watched.borrow_mut();
        if watched.iter().any(|known| known == path) {
            return;
        }
        let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
        else {
            return;
        };
        watched.push(path.into());
        // Lives as long as the thread, which is as long as the program.
        let name: &'static str = Box::leak(name.to_string().into_boxed_str());
        let path = path.to_path_buf();
        config::watch(dir.into(), name, move || {
            let path = path.clone();
            let _ = slint::invoke_from_event_loop(move || {
                with(|app| {
                    let document = app.document.borrow();
                    let ours = document.path.as_ref() == Some(&path);
                    if ours && document.stamp != stamp(&path) {
                        drop(document);
                        app.warned.set(true);
                        app.note(Note::Changed, "");
                    }
                })
            });
        });
    }

    // --- Changing text ---

    /// Selected text as offsets.
    fn selection(&self) -> Range<usize> {
        let (a, b) = (self.window.get_anchor().max(0), self.window.get_cursor().max(0));
        a.min(b) as usize..a.max(b) as usize
    }

    /// For what cannot be typed.
    fn set_text(&self, text: String, cursor: usize) {
        let mut undo = self.undo.borrow_mut();
        if undo.len() == UNDO_STEPS {
            undo.remove(0);
        }
        let step = Undo {
            before: self.window.get_text(),
            after: text.into(),
            cursor: self.selection().end,
        };
        self.window.set_text(step.after.clone());
        undo.push(step);
        drop(undo);
        self.window.invoke_select(cursor as i32, cursor as i32);
        self.edited();
    }

    /// Spaces up to the next stop, or a real tab where the file already has them.
    fn tab(&self) {
        let text = self.window.get_text();
        let selection = self.selection();
        if text.contains('\t') {
            let mut new = text.to_string();
            new.replace_range(selection.clone(), "\t");
            self.set_text(new, selection.start + 1);
        } else {
            let (_, column) = position(&text, selection.start);
            let spaces = " ".repeat(4 - (column - 1) % 4);
            common::type_into(&self.window.as_weak(), spaces.into());
        }
    }

    fn find(&self, query: &str, back: bool) -> bool {
        let text = self.window.get_text();
        let found = matches(&text, query);
        self.window.set_matches(found.len() as i32);
        let selection = self.selection();
        let next = if back {
            found.iter().rev().find(|m| m.end <= selection.start).or(found.last())
        } else {
            found.iter().find(|m| m.start >= selection.end).or(found.first())
        };
        if let Some(next) = next {
            self.window.invoke_select(next.start as i32, next.end as i32);
        }
        next.is_some()
    }

    fn replace(&self, query: &str, replacement: &str) {
        let text = self.window.get_text();
        let selection = self.selection();
        // The first click only shows what would be replaced.
        if matches(&text, query).contains(&selection) {
            let mut new = text.to_string();
            new.replace_range(selection.clone(), replacement);
            self.set_text(new, selection.start + replacement.len());
        }
        self.find(query, false);
    }

    fn replace_all(&self, query: &str, replacement: &str) {
        let text = self.window.get_text();
        let found = matches(&text, query);
        if found.is_empty() {
            self.window.set_matches(0);
            return;
        }
        let mut new = String::with_capacity(text.len());
        let mut end = 0;
        for part in &found {
            new.push_str(&text[end..part.start]);
            new.push_str(replacement);
            end = part.end;
        }
        new.push_str(&text[end..]);
        self.set_text(new, 0);
        self.window.set_matches(found.len() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rde-editor-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn keeps_line_endings() {
        let dir = dir("endings");
        let file = dir.join("a");
        for bytes in ["a\r\nb\r\n", "a\nb", "\u{feff}a\r\n", "a\r\nb\n", "", "a\rb"] {
            fs::write(&file, bytes).unwrap();
            let document = Document::read(&file).unwrap();
            assert_eq!(document.bytes(&document.saved), bytes.as_bytes(), "{bytes:?}");
        }
        fs::write(&file, "a\r\nb\r\n").unwrap();
        assert_eq!(Document::read(&file).unwrap().saved, "a\nb\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_what_it_would_break() {
        let dir = dir("refuse");
        let file = dir.join("a");
        let problem = |bytes: &[u8]| {
            fs::write(&file, bytes).unwrap();
            Document::read(&file).err()
        };
        assert_eq!(problem(b"\xff\xfea"), Some(Unreadable::NotText));
        assert_eq!(problem(b"a\0b"), Some(Unreadable::NotText));
        assert_eq!(problem(&vec![b'a'; LIMIT as usize + 1]), Some(Unreadable::TooLarge));
        assert_eq!(problem(&vec![b'a'; LIMIT as usize]), None);
        assert_eq!(Document::read(&dir).err(), Some(Unreadable::NotText));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saving_keeps_links_and_permissions() {
        let dir = dir("save");
        let (file, link, hard) = (dir.join("a"), dir.join("link"), dir.join("hard"));
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        symlink("a", &link).unwrap();
        write(&link, b"new").unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o750);
        // Both names still show the same file.
        fs::hard_link(&file, &hard).unwrap();
        write(&file, b"newer").unwrap();
        assert_eq!(fs::read(&hard).unwrap(), b"newer");
        write(&dir.join("fresh"), b"x").unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_text() {
        assert_eq!(matches("Aa aA", "aa"), [0..2, 3..5]);
        assert_eq!(matches("aaab", "aa").len(), 1);
        assert_eq!(matches("ÄÖ äö", "äö"), [0..4, 5..9]);
        // A letter that gets longer in lower case.
        assert_eq!(matches("İx x", "x"), [2..3, 4..5]);
        assert!(matches("abc", "").is_empty());
        assert!(matches("ab", "abc").is_empty());
    }

    #[test]
    fn cursor_positions() {
        assert_eq!(position("", 0), (1, 1));
        assert_eq!(position("ab\nü.", 6), (2, 3));
        assert_eq!(position("ab\n", 3), (2, 1));
    }
}
