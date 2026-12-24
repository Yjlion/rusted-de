//! Shows what the system and its programs have written down.

use crate::{
    Chooser, LogKind, LogLevel, LogNote as Note, LogRow, LogSource, LogsWindow, chooser, common,
    themed,
};
use flate2::read::MultiGzDecoder;
use rde_common::config::Config;
use rde_common::{log, sort::natural, xdg};
use slint::{ComponentHandle, Global, Model, ModelNotify, ModelRc, ModelTracker, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const FOLDER: &str = "/var/log";
const SYSTEM: &str = "/var/log/messages";
const KERNEL: &str = "/var/log/dmesg";
/// So much is read at first, and twice as much with every wish for more.
const FIRST: u64 = 2 << 20;
/// Lists of logins and the like, which are not text.
const NOT_TEXT: [&str; 5] = ["btmp", "faillog", "lastlog", "utmp", "wtmp"];

/// One log; a full file is put away under another name, and a new one begins.
struct Source {
    kind: LogKind,
    path: PathBuf,
}

#[derive(Debug, PartialEq)]
struct Entry<'a> {
    time: &'a str,
    program: &'a str,
    text: &'a str,
    level: LogLevel,
}

/// The lines that are shown. They are taken apart only when they come into view.
#[derive(Default)]
struct Lines {
    text: RefCell<Vec<u8>>,
    shown: RefCell<Vec<(u32, u32)>>,
    /// First and last selected line; the second one moves.
    selected: Cell<Option<(usize, usize)>>,
    notify: ModelNotify,
}

impl Lines {
    fn is_selected(&self, index: usize) -> bool {
        self.selected.get().is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&index))
    }

    fn with<R>(&self, index: usize, action: impl FnOnce(&str) -> R) -> Option<R> {
        let (start, end) = *self.shown.borrow().get(index)?;
        let text = self.text.borrow();
        Some(action(&String::from_utf8_lossy(&text[start as usize..end as usize])))
    }
}

impl Model for Lines {
    type Data = LogRow;

    fn row_count(&self) -> usize {
        self.shown.borrow().len()
    }

    fn row_data(&self, index: usize) -> Option<LogRow> {
        self.with(index, |line| {
            let entry = parse(line);
            LogRow {
                time: entry.time.into(),
                program: entry.program.into(),
                // A line of the list is short; the whole text is shown below.
                text: entry.text.chars().take(400).collect::<String>().into(),
                level: entry.level,
                selected: self.is_selected(index),
            }
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

struct App {
    window: LogsWindow,
    sources: Vec<Source>,
    lines: Rc<Lines>,
    limit: Cell<u64>,
    /// Inode and size of the newest file, as far as it has been read.
    read: Cell<Option<(u64, u64)>>,
    search: RefCell<String>,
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
    let window = LogsWindow::new()?;
    slint::set_xdg_app_id("rde-logs")?;
    let config = Config::load();
    themed!(&window, &config);
    window.set_menu_bar(config.menu_bar.logs);
    let mut sources = sources();
    let mut current = 0;
    match arguments.as_slice() {
        [option, name] if option == "--program" => {
            window.set_program(name.to_string_lossy().as_ref().into());
        }
        [path] => {
            let path = common::path_argument(path);
            current = sources.iter().position(|s| s.path == path).unwrap_or(sources.len());
            if current == sources.len() {
                sources.push(Source { kind: LogKind::File, path });
            }
        }
        _ => {}
    }
    let app = Rc::new(App {
        window,
        sources,
        lines: Rc::default(),
        limit: Cell::new(FIRST),
        read: Cell::default(),
        search: RefCell::default(),
    });
    APP.set(Some(app.clone()));
    app.window.set_rows(ModelRc::from(app.lines.clone()));
    app.name_sources();
    app.window.set_source(current as i32);
    app.connect();
    app.load();
    let watcher = common::Watcher::new(|| {
        let _ = slint::invoke_from_event_loop(|| with(App::follow));
    });
    match &watcher {
        Ok(watcher) => {
            for source in &app.sources {
                // Adding a folder again changes nothing.
                watcher.add(source.path.parent().unwrap_or(Path::new("/")));
            }
        }
        Err(error) => log!("cannot follow the logs: {error}"),
    }
    common::on_settings(|config| {
        with(|app| {
            themed!(&app.window, &config);
            app.window.set_menu_bar(config.menu_bar.logs);
            app.name_sources();
        })
    });
    app.window.show()?;
    // The list has its size only now.
    slint::Timer::single_shot(std::time::Duration::ZERO, || {
        with(|app| app.window.invoke_to_end());
    });
    slint::run_event_loop()?;
    Ok(())
}

/// `messages.0`, `messages-20261223.gz` and `messages` all belong to `messages`.
fn base_name(name: &str) -> &str {
    let name = name.strip_suffix(".gz").unwrap_or(name);
    let name = name.strip_suffix(".old").unwrap_or(name);
    match name.rsplit_once(['.', '-']) {
        Some((base, number))
            if !base.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && !number.is_empty() =>
        {
            base
        }
        _ => name,
    }
}

fn sources() -> Vec<Source> {
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let state = state.unwrap_or_else(|| xdg::home().join(".local/state"));
    let mut sources = vec![Source { kind: LogKind::System, path: SYSTEM.into() }];
    if Path::new(KERNEL).exists() {
        sources.push(Source { kind: LogKind::Kernel, path: KERNEL.into() });
    }
    sources.push(Source { kind: LogKind::Session, path: state.join("rusted-de/session.log") });
    let mut others = Vec::new();
    find_logs(Path::new(FOLDER), true, &mut others);
    others.retain(|path| path != Path::new(SYSTEM) && path != Path::new(KERNEL));
    others.sort_by(|a, b| natural(&a.to_string_lossy(), &b.to_string_lossy()));
    others.dedup();
    sources.extend(others.into_iter().map(|path| Source { kind: LogKind::File, path }));
    sources
}

fn find_logs(folder: &Path, deeper: bool, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && deeper => find_logs(&path, false, found),
            Ok(kind) if kind.is_file() => {
                let base = base_name(name);
                if !NOT_TEXT.contains(&base) && !base.ends_with(".journal") && is_text(&path) {
                    found.push(folder.join(base));
                }
            }
            _ => {}
        }
    }
}

/// What may not be read counts as text, too: the window then says why it shows nothing.
fn is_text(path: &Path) -> bool {
    let mut start = Vec::new();
    match File::open(path).and_then(|file| file.take(512).read_to_end(&mut start)) {
        Ok(_) => path.extension().is_some_and(|e| e == "gz") || !start.contains(&0),
        Err(error) => error.kind() == io::ErrorKind::PermissionDenied,
    }
}

/// The files of one log, the newest first.
fn parts(path: &Path) -> Vec<PathBuf> {
    let base = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut parts = BTreeMap::new();
    let folder = path.parent().unwrap_or(Path::new("/"));
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != base && base_name(&name) == base {
            let changed = entry.metadata().map(|m| (m.mtime(), m.mtime_nsec())).unwrap_or_default();
            parts.insert((changed, name), entry.path());
        }
    }
    let older = parts.into_values().rev();
    std::iter::once(path.to_path_buf()).chain(older).collect()
}

/// The last bytes of a file, from the start of a line, and whether there are more.
fn tail(path: &Path, limit: u64) -> io::Result<(Vec<u8>, bool)> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    if path.extension().is_some_and(|e| e == "gz") {
        // Small files can be made to unpack into huge ones.
        let mut all = MultiGzDecoder::new(file).take(limit + 1);
        all.read_to_end(&mut bytes)?;
        let more = bytes.len() as u64 > limit;
        bytes.truncate(limit as usize);
        return Ok((bytes, more));
    }
    let size = file.metadata()?.len();
    if size <= limit {
        file.take(limit).read_to_end(&mut bytes)?;
        return Ok((bytes, false));
    }
    file.seek(SeekFrom::Start(size - limit))?;
    file.take(limit).read_to_end(&mut bytes)?;
    let line = bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1);
    bytes.drain(..line);
    Ok((bytes, true))
}

fn level_of(word: &str) -> Option<LogLevel> {
    Some(match word {
        "emerg" | "panic" | "alert" | "crit" | "err" | "error" => LogLevel::Error,
        "warn" | "warning" => LogLevel::Warning,
        "notice" => LogLevel::Notice,
        "info" => LogLevel::Info,
        "debug" => LogLevel::Debug,
        _ => return None,
    })
}

/// For logs that say it only in words.
fn guess(text: &str) -> LogLevel {
    let start: String = text.chars().take(80).collect::<String>().to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| start.contains(word));
    if has(&["error:", "[error]", "(ee)", "fatal", "panicked at"]) {
        LogLevel::Error
    } else if has(&["warning:", "[warn", "(ww)", "warn "]) {
        LogLevel::Warning
    } else {
        LogLevel::None
    }
}

/// `Dec 23 14:00:00` or `2026-12-23T14:00:00+01:00`, and what comes after it.
fn split_time(line: &str) -> Option<(&str, &str)> {
    const MONTHS: &str = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";
    let bytes = line.as_bytes();
    let clock = |at: usize| {
        bytes.get(at..at + 8).is_some_and(|part| {
            part.iter().enumerate().all(|(i, b)| match i {
                2 | 5 => *b == b':',
                _ => b.is_ascii_digit(),
            })
        })
    };
    if clock(7) && line.get(..3).is_some_and(|m| MONTHS.split(' ').any(|month| month == m)) {
        return Some((&line[..15], line[15..].trim_start()));
    }
    let date = bytes.get(..10).is_some_and(|part| {
        part.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
    });
    if date && clock(11) && matches!(bytes[10], b'T' | b' ') {
        let end = line[19..].find(' ').map_or(line.len(), |i| 19 + i);
        return Some((line.get(..19)?, line[end..].trim_start()));
    }
    None
}

/// A word such as `sshd[123]` or `NetworkManager` before a colon.
fn split_program(text: &str) -> Option<(&str, &str)> {
    let (program, rest) =
        text.split_once(": ").or_else(|| text.strip_suffix(':').map(|t| (t, "")))?;
    let name = program.split('[').next()?;
    let plain = (1..=40).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
        && program.chars().all(|c| c.is_ascii_alphanumeric() || "/._-[]()".contains(c));
    plain.then(|| (name.rsplit('/').next().unwrap_or(name), rest))
}

fn parse(line: &str) -> Entry<'_> {
    let line = line.trim_end();
    if let Some(rest) = line.strip_prefix('[')
        && let Some((time, text)) = rest.split_once(']')
        && time.trim().bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && time.contains('.')
    {
        // The kernel: seconds since the start.
        let text = text.trim_start();
        return Entry { time: time.trim(), program: "", text, level: guess(text) };
    }
    let (time, mut rest) = split_time(line).unwrap_or(("", line));
    let mut level = None;
    if !time.is_empty() {
        // `host facility.level`, both of which may be missing.
        let words: Vec<&str> = rest.splitn(3, ' ').collect();
        let importance = |word: &str| level_of(word.split_once('.')?.1);
        if let Some(found) = words.first().and_then(|w| importance(w)) {
            level = Some(found);
            rest = rest[words[0].len()..].trim_start();
        } else if let Some(found) = words.get(1).and_then(|w| importance(w)) {
            level = Some(found);
            rest = words.get(2).copied().unwrap_or("");
        } else if words.len() == 3 && !words[0].ends_with(':') && split_program(rest).is_none() {
            // Only a host.
            let after = &rest[words[0].len() + 1..];
            if split_program(after).is_some() {
                rest = after;
            }
        }
    }
    let (program, text) = split_program(rest).unwrap_or(("", rest));
    Entry { time, program, text, level: level.unwrap_or_else(|| guess(rest)) }
}

/// `sshd` also means `sshd-session`, and capital letters do not count.
fn is_program(program: &str, wanted: &str) -> bool {
    let (program, wanted) = (program.to_lowercase(), wanted.to_lowercase());
    program.strip_prefix(&wanted).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

fn wanted(line: &str, search: &str, program: &str, level: i32) -> bool {
    if line.trim().is_empty() || !search.is_empty() && !line.to_lowercase().contains(search) {
        return false;
    }
    if program.is_empty() && level == 0 {
        return true;
    }
    let entry = parse(line);
    (program.is_empty() || is_program(entry.program, program))
        && match level {
            0 => true,
            1 => matches!(entry.level, LogLevel::Warning | LogLevel::Error),
            _ => entry.level == LogLevel::Error,
        }
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_menu_bar_switched(|shown| {
            common::save_settings(|config| config.menu_bar.logs = shown)
        });
        window.on_quit(|| with(|app| common::close(&app.window)));
        window.on_pick_source(|_| {
            with(|app| {
                app.limit.set(FIRST);
                app.load();
            })
        });
        window.on_refresh(|| with(App::load));
        window.on_load_older(|| {
            with(|app| {
                app.limit.set(app.limit.get() * 2);
                app.load();
                app.window.invoke_reveal(0);
            })
        });
        window.on_search(|text| {
            with(|app| {
                *app.search.borrow_mut() = text.trim().to_lowercase();
                app.filter_again();
            })
        });
        window.on_pick_level(|_| with(App::filter_again));
        window.on_only_program(|program| {
            with(|app| {
                app.window.set_program(program);
                app.filter_again();
            })
        });
        window.on_pressed(|index, more| with(|app| app.select(index as usize, more)));
        window.on_step(|by, more| {
            with(|app| {
                let last = app.lines.row_count().saturating_sub(1);
                let now = app.lines.selected.get().map_or(last, |(_, now)| now);
                let new = now.saturating_add_signed(by as isize).min(last);
                app.select(new, more);
                app.window.invoke_reveal(new as i32);
            })
        });
        window.on_select_all(|| {
            with(|app| {
                app.lines.selected.set(app.lines.row_count().checked_sub(1).map(|last| (0, last)));
                app.show_selection();
            })
        });
        window.on_copy(|| {
            with(|app| {
                let text = app.selection();
                if !text.is_empty()
                    && let Err(error) = common::copy(None, text.as_bytes())
                {
                    log!("cannot copy: {error}");
                }
            })
        });
        window.on_save(|| with(App::save));
    }

    /// Again after a change of the language.
    fn name_sources(&self) {
        let names = self.sources.iter().map(|source| {
            let name = source.path.strip_prefix(FOLDER).unwrap_or(&source.path);
            let name = name.to_string_lossy().as_ref().into();
            self.window.invoke_name_of(LogSource { kind: source.kind, name })
        });
        self.window.set_source_names(ModelRc::new(VecModel::from_iter(names)));
    }

    fn source(&self) -> Option<&Source> {
        self.sources.get(usize::try_from(self.window.get_source()).ok()?)
    }

    fn load(&self) {
        let Some(source) = self.source() else { return };
        let limit = self.limit.get();
        let mut texts = Vec::new();
        let mut size = 0;
        let mut older = false;
        let mut problem = None;
        self.read.set(None);
        for (index, part) in parts(&source.path).iter().enumerate() {
            if size >= limit {
                older = true;
                break;
            }
            match tail(part, limit - size) {
                Ok((bytes, more)) => {
                    if index == 0 {
                        self.remember(part, bytes.len() as u64, more);
                    }
                    size += bytes.len() as u64;
                    texts.push(bytes);
                    if more {
                        older = true;
                        break;
                    }
                }
                // The newest part counts.
                Err(error) if index == 0 => problem = Some(error),
                Err(error) => log!("{}: {error}", part.display()),
            }
        }
        let note = match &problem {
            None => Note::None,
            Some(error) if error.kind() == io::ErrorKind::PermissionDenied => Note::NotAllowed,
            Some(error) if error.kind() == io::ErrorKind::NotFound && size == 0 => Note::Missing,
            Some(error) if error.kind() == io::ErrorKind::NotFound => {
                log!("{}: {error}", source.path.display());
                Note::None
            }
            Some(error) => {
                self.window.set_detail(error.to_string().into());
                Note::Failed
            }
        };
        texts.reverse();
        self.window.set_note(note);
        self.window.set_older(older);
        *self.lines.text.borrow_mut() = texts.concat();
        self.filter_again();
    }

    fn remember(&self, path: &Path, read: u64, more: bool) {
        // With more in the file than was read, the end is what matters.
        let state = fs::metadata(path).ok();
        self.read.set(state.map(|m| (m.ino(), if more { m.len() } else { read })));
    }

    /// Something in one of the folders has changed; most of the time it is a new line.
    fn follow(&self) {
        let Some(source) = self.source() else { return };
        let Ok(state) = fs::metadata(&source.path) else { return };
        let before = self.read.get();
        if before == Some((state.ino(), state.len())) {
            return;
        }
        let end = self.window.invoke_at_end();
        let appended = before.filter(|(inode, size)| *inode == state.ino() && *size <= state.len());
        let too_much = self.lines.text.borrow().len() as u64 > 2 * self.limit.get();
        match appended {
            Some((inode, size)) if !too_much => {
                let mut new = Vec::new();
                let read = File::open(&source.path).and_then(|mut file| {
                    file.seek(SeekFrom::Start(size))?;
                    file.take(self.limit.get()).read_to_end(&mut new)
                });
                // Not a word about it: this may be the log our own messages go to.
                if read.is_err() {
                    return;
                }
                self.read.set(Some((inode, size + new.len() as u64)));
                self.lines.text.borrow_mut().extend_from_slice(&new);
                self.filter();
            }
            // The file was put away, or somebody has emptied it.
            _ => self.load(),
        }
        if end {
            self.window.invoke_to_end();
        }
    }

    fn filter_again(&self) {
        self.lines.selected.set(None);
        self.filter();
        self.show_selection();
        self.window.invoke_to_end();
    }

    fn filter(&self) {
        let (program, level) = (self.window.get_program(), self.window.get_level());
        let search = self.search.borrow();
        let mut shown = Vec::new();
        {
            let text = self.lines.text.borrow();
            let mut start = 0;
            for line in text.split_inclusive(|b| *b == b'\n') {
                if wanted(&String::from_utf8_lossy(line), &search, &program, level) {
                    shown.push((start as u32, (start + line.len()) as u32));
                }
                start += line.len();
            }
        }
        *self.lines.shown.borrow_mut() = shown;
        self.lines.notify.reset();
    }

    fn select(&self, index: usize, more: bool) {
        if index >= self.lines.row_count() {
            return;
        }
        let anchor = self.lines.selected.get().map(|(anchor, _)| anchor).filter(|_| more);
        self.lines.selected.set(Some((anchor.unwrap_or(index), index)));
        self.show_selection();
    }

    fn show_selection(&self) {
        let window = &self.window;
        let selected = self.lines.selected.get();
        window.set_selected_count(selected.map_or(0, |(a, b)| a.abs_diff(b) as i32 + 1));
        // Several lines are not shown in full; the program is the one of the last.
        let line = selected.filter(|(a, b)| a == b).map(|(_, b)| b);
        let message = line.and_then(|line| self.lines.with(line, |l| l.trim_end().to_string()));
        window
            .set_message(message.unwrap_or_default().chars().take(8000).collect::<String>().into());
        let program =
            selected.and_then(|(_, b)| self.lines.with(b, |l| parse(l).program.to_string()));
        window.set_selected_program(program.unwrap_or_default().into());
        self.lines.notify.reset();
    }

    fn joined(&self, lines: impl Iterator<Item = usize>) -> String {
        lines
            .filter_map(|index| self.lines.with(index, |line| format!("{}\n", line.trim_end())))
            .collect()
    }

    fn selection(&self) -> String {
        let Some((a, b)) = self.lines.selected.get() else { return String::new() };
        self.joined(a.min(b)..=a.max(b))
    }

    fn save(&self) {
        let Some(source) = self.source() else { return };
        let name = source.path.file_stem().unwrap_or_default().to_string_lossy();
        let chooser = Global::<LogsWindow>::as_weak(&self.window.global::<Chooser>());
        chooser::open(
            chooser,
            &xdg::home(),
            Some(&format!("{name}.txt")),
            |_| true,
            |path| {
                with(|app| {
                    let text = app.joined(0..app.lines.row_count());
                    app.window.set_note(match fs::write(&path, text) {
                        Ok(()) => Note::None,
                        Err(error) => {
                            app.window.set_detail(error.to_string().into());
                            Note::SaveFailed
                        }
                    });
                })
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry<'a>(time: &'a str, program: &'a str, text: &'a str, level: LogLevel) -> Entry<'a> {
        Entry { time, program, text, level }
    }

    #[test]
    fn lines_of_syslog() {
        assert_eq!(
            parse("Dec 23 14:00:00 box auth.info sshd[12]: Server listening: yes\n"),
            entry("Dec 23 14:00:00", "sshd", "Server listening: yes", LogLevel::Info)
        );
        assert_eq!(
            parse("Dec  3 14:00:00 daemon.err /usr/sbin/crond[1]: x"),
            entry("Dec  3 14:00:00", "crond", "x", LogLevel::Error)
        );
        assert_eq!(
            parse("Dec  3 14:00:00 box kern.warn kernel: [    1.5] usb 1-1: slow"),
            entry("Dec  3 14:00:00", "kernel", "[    1.5] usb 1-1: slow", LogLevel::Warning)
        );
        assert_eq!(
            parse("2026-12-23T14:00:00.123+01:00 box NetworkManager[7]: <info> hi"),
            entry("2026-12-23T14:00:00", "NetworkManager", "<info> hi", LogLevel::None)
        );
        // No program, and nothing after the date.
        assert_eq!(parse("Dec 23 14:00:00 box daemon.info -- MARK --").text, "-- MARK --");
        assert_eq!(parse("Dec 23 14:00:00"), entry("Dec 23 14:00:00", "", "", LogLevel::None));
    }

    #[test]
    fn other_lines() {
        assert_eq!(
            parse("[    0.123456] ACPI Error: bad"),
            entry("0.123456", "", "ACPI Error: bad", LogLevel::Error)
        );
        assert_eq!(
            parse("rde-panel: no battery"),
            entry("", "rde-panel", "no battery", LogLevel::None)
        );
        assert_eq!(parse("00:01 [ERROR] [x.c:1] y").level, LogLevel::Error);
        for line in ["", "ü", "Dec 23 14:00:0ü", "Dezé 3 14:00:00 x", "[", "[]", "é: x", ": x"]
        {
            parse(line);
        }
    }

    #[test]
    fn filters() {
        let line = "Dec 23 14:00:00 box auth.err sshd-session[12]: Failed Password";
        assert!(wanted(line, "", "", 0) && wanted(line, "failed pass", "SSHD", 2));
        assert!(!wanted(line, "other", "", 0) && !wanted(line, "", "ssh", 0));
        assert!(!wanted(&line.replace("err", "info"), "", "", 1) && !wanted(" \n", "", "", 0));
    }

    #[test]
    fn names_of_parts() {
        for name in ["messages", "messages.0", "messages-20261223", "messages.2.gz", "messages.old"]
        {
            assert_eq!(base_name(name), "messages", "{name}");
        }
        assert_eq!(base_name("Xorg.0.log"), "Xorg.0.log");
        assert_eq!(base_name("apk.log"), "apk.log");
    }

    #[test]
    fn reads_the_end() {
        let folder = std::env::temp_dir().join(format!("rde-logs-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("messages");
        fs::write(&file, "first\nsecond\nthird\n").unwrap();
        fs::write(folder.join("messages.0"), "older\n").unwrap();
        fs::write(folder.join("messages.txt"), "other\n").unwrap();
        assert_eq!(tail(&file, 100).unwrap(), (b"first\nsecond\nthird\n".to_vec(), false));
        assert_eq!(tail(&file, 9).unwrap(), (b"third\n".to_vec(), true));
        assert_eq!(parts(&file), [file.clone(), folder.join("messages.0")]);
        assert!(is_text(&file));
        fs::write(&file, [1, 0, 2]).unwrap();
        assert!(!is_text(&file));
        fs::remove_dir_all(&folder).unwrap();
    }
}
