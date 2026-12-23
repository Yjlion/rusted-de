use crate::drives::{self, Drive};
use crate::folder::Watcher;
use crate::listing::{self, Entry, Sort};
use crate::ops::{self, Answer, Job, Reply, Report, Worker};
use crate::shelf::Shelf;
use crate::thumbnails::{Key as Thumbnail, Thumbnails};
use crate::trash;
use rde_common::config::Config;
use rde_common::desktop::{self, App as Program};
use rde_common::mime::{self, Types};
use rde_common::{apply_theme, keys, locale, log, time, xdg};
use slint::platform::Key;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::error::Error;
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

slint::include_modules!();

/// Read on the first listing, off the user interface thread.
static TYPES: LazyLock<Types> = LazyLock::new(Types::load);

#[derive(Default)]
struct State {
    dir: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    /// Everything in the folder, sorted.
    all: Vec<Entry>,
    /// What passes the filter, in the order on screen.
    shown: Vec<Entry>,
    filter: String,
    sort: Sort,
    descending: bool,
    hidden: bool,
    selected: HashSet<PathBuf>,
    cursor: Option<usize>,
    /// Where a Shift selection starts.
    anchor: Option<usize>,
    /// Selected once the next listing arrives.
    select_next: Vec<PathBuf>,
    /// Only the newest listing counts.
    generation: u64,
    places: Vec<(Place, PathBuf)>,
    drives: Vec<Drive>,
    jobs: VecDeque<Job>,
    running: Option<Running>,
    typed: String,
    typed_at: Option<Instant>,
    shelf: Shelf,
    /// What the open dialog is about.
    targets: Vec<PathBuf>,
    programs: Vec<Program>,
    mime: String,
}

struct Running {
    replies: Sender<Reply>,
    cancel: Arc<AtomicBool>,
}

type Later = Box<dyn FnOnce(&App)>;

struct App {
    window: FilesWindow,
    config: RefCell<Config>,
    state: RefCell<State>,
    rows: Rc<VecModel<Row>>,
    thumbnails: Thumbnails,
    watcher: Option<Watcher>,
    /// Dialogs that wait until the current one is closed.
    waiting: RefCell<VecDeque<Later>>,
    visible: Cell<(usize, usize)>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

/// From any thread.
fn post(action: impl FnOnce(&App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(action));
}

pub fn run(argument: Option<OsString>) -> Result<(), Box<dyn Error>> {
    let config = Config::load();
    let window = FilesWindow::new()?;
    // Lets the panel find the icon of the window.
    slint::set_xdg_app_id(env!("CARGO_PKG_NAME"))?;
    apply_theme!(&window, Theme, &config);
    window.set_grid(config.files.grid);
    window.set_hidden_shown(config.files.show_hidden);
    let rows = Rc::new(VecModel::default());
    window.set_rows(ModelRc::from(rows.clone()));
    let state = State { hidden: config.files.show_hidden, ..Default::default() };
    let watcher = Watcher::new(|| post(|app| app.reload()))
        .inspect_err(|error| log!("cannot watch folders: {error}"))
        .ok();
    let app = Rc::new(App {
        window,
        config: RefCell::new(config),
        state: RefCell::new(state),
        rows,
        thumbnails: Thumbnails::default(),
        watcher,
        waiting: RefCell::default(),
        visible: Cell::new((0, 0)),
    });
    APP.set(Some(app.clone()));
    app.connect();
    app.update_places();
    app.go_to_text(argument.as_deref().unwrap_or(xdg::home().as_os_str()));
    drives::watch(|drives| {
        post(|app| {
            app.state.borrow_mut().drives = drives;
            app.update_places();
        })
    });
    let config_dir = Config::path().parent().map(Path::to_path_buf).unwrap_or_default();
    rde_common::config::watch(config_dir, "config.toml", || post(App::config_changed));
    app.window.run()?;
    app.stop();
    Ok(())
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_back(|| with(|app| app.travel(true)));
        window.on_forward(|| with(|app| app.travel(false)));
        window.on_up(|| with(App::up));
        window.on_crumb(|index| with(|app| app.crumb(index as usize)));
        window.on_go_to(|text| with(|app| app.go_to_text(OsString::from(text.as_str()).as_ref())));
        window.on_place(|index| with(|app| app.place(index as usize)));
        window.on_unmount(|index| with(|app| app.unmount(index as usize)));
        window.on_filter(|text| {
            with(|app| {
                app.state.borrow_mut().filter = text.to_lowercase();
                app.show();
            })
        });
        window.on_sort_by(|by| with(|app| app.sort_by(by)));
        window.on_toggle_grid(|| with(App::toggle_grid));
        window.on_pressed(|index, ctrl, shift| {
            with(|app| match usize::try_from(index) {
                Ok(index) => app.select(index, ctrl, shift),
                Err(_) if !ctrl && !shift => app.select_only(None),
                Err(_) => {}
            })
        });
        window.on_context(|index| {
            with(|app| {
                let paste = !Shelf::load().paths.is_empty();
                app.window.set_can_paste(paste);
                if let Ok(index) = usize::try_from(index) {
                    let state = app.state.borrow();
                    let known = state.shown.get(index);
                    if known.is_some_and(|e| !state.selected.contains(&e.path)) {
                        drop(state);
                        app.select_only(Some(index));
                    }
                }
            })
        });
        window.on_opened(|index| {
            with(|app| {
                app.select_only(Some(index as usize));
                app.open();
            })
        });
        window.on_key(|text, ctrl, alt, shift| {
            let mut used = false;
            with(|app| used = app.key(&text, ctrl, alt, shift));
            used
        });
        window.on_act(|action| with(|app| app.act(action)));
        window.on_visible_range(|first, count| {
            with(|app| {
                app.visible.set((first.max(0) as usize, count.max(0) as usize));
                app.want_thumbnails();
            })
        });
        window.on_cancel_work(|| {
            with(|app| {
                let mut state = app.state.borrow_mut();
                state.jobs.clear();
                if let Some(running) = &state.running {
                    running.cancel.store(true, Ordering::Relaxed);
                }
            })
        });
        window.on_name_chosen(|name| with(|app| app.name_chosen(&name)));
        window.on_delete_confirmed(|| {
            with(|app| {
                let paths = std::mem::take(&mut app.state.borrow_mut().targets);
                app.close_dialog();
                app.start(Job::Delete(paths));
            })
        });
        window.on_conflict_answer(|choice, all| {
            with(|app| {
                let answer = match choice {
                    Choice::Replace => Answer::Replace,
                    Choice::KeepBoth => Answer::KeepBoth,
                    Choice::Skip => Answer::Skip,
                    Choice::Cancel => Answer::Cancel,
                };
                if let Some(running) = &app.state.borrow().running {
                    let _ = running.replies.send((answer, all));
                }
                app.close_dialog();
            })
        });
        window.on_program_chosen(|index, always| {
            with(|app| app.program_chosen(index as usize, always))
        });
        window.on_dialog_closed(|| with(App::close_dialog));
    }

    /// Lets a running copy finish its current file cleanly before we exit.
    fn stop(&self) {
        let running = self.state.borrow_mut().running.take();
        if let Some(running) = running {
            running.cancel.store(true, Ordering::Relaxed);
            // Answers an open question with "cancel" by hanging up.
            let Running { replies, cancel } = running;
            drop(replies);
            // The worker drops its copy when it is done.
            while Arc::strong_count(&cancel) > 1 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    fn config_changed(&self) {
        let config = Config::load();
        if *self.config.borrow() == config {
            return;
        }
        apply_theme!(&self.window, Theme, &config);
        self.window.set_grid(config.files.grid);
        let hidden = config.files.show_hidden;
        self.window.set_hidden_shown(hidden);
        *self.config.borrow_mut() = config;
        if std::mem::replace(&mut self.state.borrow_mut().hidden, hidden) != hidden {
            self.reload();
        }
    }

    fn save_config(&self, change: impl FnOnce(&mut Config)) {
        match Config::update(change) {
            Ok(config) => *self.config.borrow_mut() = config,
            Err(error) => log!("cannot save the configuration: {error}"),
        }
    }

    // --- Going places ---

    fn go_to_text(&self, text: &std::ffi::OsStr) {
        let bytes = text.as_bytes();
        let path = if let Some(uri) = bytes.strip_prefix(b"file://") {
            trash::decode(&String::from_utf8_lossy(uri))
        } else if bytes == b"~" {
            xdg::home()
        } else if let Some(rest) = bytes.strip_prefix(b"~/") {
            xdg::home().join(std::ffi::OsStr::from_bytes(rest))
        } else {
            let state = self.state.borrow();
            // Not yet anywhere: relative to where we were started.
            if state.dir.as_os_str().is_empty() {
                std::path::absolute(text).unwrap_or_else(|_| xdg::home())
            } else {
                state.dir.join(text)
            }
        };
        let path = normalize(&path);
        match path.parent() {
            Some(parent) if path.is_file() => {
                self.state.borrow_mut().select_next = vec![path.clone()];
                self.go(parent.into());
            }
            _ => self.go(path),
        }
    }

    fn go(&self, dir: PathBuf) {
        {
            let mut state = self.state.borrow_mut();
            if state.dir != dir && !state.dir.as_os_str().is_empty() {
                let old = state.dir.clone();
                state.back.push(old);
                state.forward.clear();
            }
        }
        self.enter(dir);
    }

    fn travel(&self, back: bool) {
        let target = {
            let state = &mut *self.state.borrow_mut();
            let (from, to) = if back {
                (&mut state.back, &mut state.forward)
            } else {
                (&mut state.forward, &mut state.back)
            };
            let target = from.pop();
            if target.is_some() {
                to.push(state.dir.clone());
                state.select_next = vec![state.dir.clone()];
            }
            target
        };
        if let Some(dir) = target {
            self.enter(dir);
        }
    }

    fn up(&self) {
        let (dir, in_trash) = (self.state.borrow().dir.clone(), self.window.get_in_trash());
        if let Some(parent) = dir.parent().filter(|_| !in_trash) {
            self.state.borrow_mut().select_next = vec![dir.clone()];
            self.go(parent.into());
        }
    }

    fn crumb(&self, index: usize) {
        let dir = self.state.borrow().dir.clone();
        let up = crumbs(&dir).len().saturating_sub(index + 1);
        if let Some(target) = dir.ancestors().nth(up).filter(|_| up > 0) {
            self.go(target.into());
        }
    }

    fn enter(&self, dir: PathBuf) {
        let in_trash = dir == trash::files_dir();
        if in_trash && let Err(error) = trash::prepare_home() {
            log!("cannot create the trash: {error}");
        }
        {
            let mut state = self.state.borrow_mut();
            state.dir = dir.clone();
            state.all.clear();
            state.selected.clear();
            state.filter.clear();
            (state.cursor, state.anchor) = (None, None);
        }
        let window = &self.window;
        window.invoke_to_top();
        window.set_view(View::Loading);
        window.set_in_trash(in_trash);
        window.set_path(text(&dir));
        window.set_heading(if in_trash { "".into() } else { file_name(&dir) });
        window.set_crumbs(model(if in_trash { Vec::new() } else { crumbs(&dir) }));
        window.set_can_up(!in_trash && dir.parent().is_some());
        window.set_can_back(!self.state.borrow().back.is_empty());
        window.set_can_forward(!self.state.borrow().forward.is_empty());
        self.show();
        self.update_places();
        if let Some(watcher) = &self.watcher {
            watcher.follow(&dir);
        }
        self.reload();
    }

    /// Reads the folder again on a short-lived thread: slow disks and network
    /// folders must not freeze the window.
    fn reload(&self) {
        let (dir, hidden, generation) = {
            let mut state = self.state.borrow_mut();
            state.generation += 1;
            (state.dir.clone(), state.hidden, state.generation)
        };
        let spawned = std::thread::Builder::new().spawn(move || {
            let entries = listing::list(&dir, hidden, &TYPES);
            let free = rustix::fs::statvfs(&dir).ok().map(|s| s.f_bavail * s.f_frsize);
            post(move |app| {
                if app.state.borrow().generation == generation {
                    app.loaded(entries, free);
                }
            });
        });
        if let Err(error) = spawned {
            log!("cannot read the folder: {error}");
        }
    }

    fn loaded(&self, entries: io::Result<Vec<Entry>>, free: Option<u64>) {
        let was_ready = self.window.get_view() == View::Ready;
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) => {
                // The folder on screen was deleted or its drive removed.
                if was_ready && error.kind() == io::ErrorKind::NotFound {
                    let dir = self.state.borrow().dir.clone();
                    if let Some(parent) = dir.ancestors().find(|p| p.is_dir()) {
                        self.enter(parent.into());
                        return;
                    }
                }
                self.window.set_view(match error.kind() {
                    io::ErrorKind::PermissionDenied => View::Denied,
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => View::Missing,
                    _ => View::Failed,
                });
                return;
            }
        };
        self.window.set_view(View::Ready);
        self.window.set_free_space(
            free.map(|bytes| listing::format_size(bytes).into()).unwrap_or_default(),
        );
        let reveal = {
            let state = &mut *self.state.borrow_mut();
            let present: HashSet<&PathBuf> = entries.iter().map(|e| &e.path).collect();
            state.selected.retain(|path| present.contains(path));
            let next = std::mem::take(&mut state.select_next);
            let next: Vec<PathBuf> = next.into_iter().filter(|p| present.contains(p)).collect();
            let first = next.first().cloned();
            if first.is_some() {
                state.selected = next.into_iter().collect();
            }
            state.all = entries;
            listing::sort(&mut state.all, state.sort, state.descending);
            first
        };
        self.show();
        if let Some(path) = reveal {
            let index = self.state.borrow().shown.iter().position(|e| e.path == path);
            if let Some(index) = index {
                self.move_to(index);
                self.window.invoke_reveal(index as i32);
            }
        }
    }

    // --- The list ---

    /// Fills the list from the state.
    fn show(&self) {
        let rows = {
            let state = &mut *self.state.borrow_mut();
            let at_cursor = state.cursor.and_then(|i| state.shown.get(i)).map(|e| e.path.clone());
            state.shown = state
                .all
                .iter()
                .filter(|e| {
                    state.filter.is_empty() || e.name.to_lowercase().contains(&state.filter)
                })
                .cloned()
                .collect();
            // If the item is gone, the keyboard goes on with its neighbour.
            state.cursor = at_cursor
                .and_then(|path| state.shown.iter().position(|e| e.path == path))
                .or(state.cursor.map(|i| i.min(state.shown.len().saturating_sub(1))))
                .filter(|_| !state.shown.is_empty());
            state.anchor = state.cursor;
            state.shelf = Shelf::load();
            state.shown.iter().map(|entry| self.row(entry, state)).collect::<Vec<_>>()
        };
        self.rows.set_vec(rows);
        self.update_status();
        self.want_thumbnails();
    }

    fn row(&self, entry: &Entry, state: &State) -> Row {
        let modified = time::local(entry.modified);
        let clock = modified.clock(self.config.borrow().panel.clock_24h);
        Row {
            name: entry.name.as_str().into(),
            kind: match entry.kind {
                listing::Kind::Folder => Kind::Folder,
                listing::Kind::File => Kind::File,
                listing::Kind::Image => Kind::Image,
                listing::Kind::Audio => Kind::Audio,
                listing::Kind::Video => Kind::Video,
                listing::Kind::Archive => Kind::Archive,
                listing::Kind::Text => Kind::Text,
                listing::Kind::Program => Kind::Program,
            },
            link: entry.link,
            size: if entry.is_dir() { "".into() } else { listing::format_size(entry.size).into() },
            modified: slint::format!("{} {clock}", modified.date()),
            selected: state.selected.contains(&entry.path),
            cut: state.shelf.cut && state.shelf.paths.contains(&entry.path),
            thumbnail: if self.window.get_grid() && entry.kind == listing::Kind::Image {
                self.thumbnails.get(&thumbnail_key(entry)).unwrap_or_default()
            } else {
                Default::default()
            },
        }
    }

    /// Brings the marks of the rows in line with the selection.
    fn update_marks(&self) {
        {
            let state = self.state.borrow();
            for (index, entry) in state.shown.iter().enumerate() {
                let selected = state.selected.contains(&entry.path);
                let cut = state.shelf.cut && state.shelf.paths.contains(&entry.path);
                if let Some(mut row) = self.rows.row_data(index)
                    && (row.selected != selected || row.cut != cut)
                {
                    (row.selected, row.cut) = (selected, cut);
                    self.rows.set_row_data(index, row);
                }
            }
        }
        self.update_status();
    }

    fn update_status(&self) {
        let state = self.state.borrow();
        let chosen = state.all.iter().filter(|e| state.selected.contains(&e.path));
        let (mut count, mut size, mut folders) = (0, 0, false);
        for entry in chosen {
            count += 1;
            size += entry.size;
            folders |= entry.is_dir();
        }
        self.window.set_selected_count(count);
        // Folder sizes are not known, so a sum would mislead.
        let size = if folders || count == 0 { String::new() } else { listing::format_size(size) };
        self.window.set_selected_size(size.into());
        self.window.set_cursor(state.cursor.map_or(-1, |i| i as i32));
    }

    fn want_thumbnails(&self) {
        let (first, count) = self.visible.get();
        let wanted = if self.window.get_grid() {
            let state = self.state.borrow();
            let visible = state.shown.iter().skip(first).take(count);
            visible.filter(|e| e.kind == listing::Kind::Image).map(thumbnail_key).collect()
        } else {
            Vec::new()
        };
        for key in &wanted {
            // Scrolled back to something still kept.
            if let Some(image) = self.thumbnails.get(key) {
                self.set_thumbnail(key, image);
            }
        }
        self.thumbnails.request(wanted, |key, pixels| {
            post(move |app| {
                app.thumbnails.put(key.clone(), pixels);
                if let Some(image) = app.thumbnails.get(&key) {
                    app.set_thumbnail(&key, image);
                }
                app.forget_thumbnails();
            })
        });
    }

    fn set_thumbnail(&self, key: &Thumbnail, image: slint::Image) {
        let state = self.state.borrow();
        let index = state.shown.iter().position(|e| e.path == key.0 && e.modified == key.1);
        if let Some(index) = index
            && let Some(mut row) = self.rows.row_data(index)
            && row.thumbnail != image
        {
            row.thumbnail = image;
            self.rows.set_row_data(index, row);
        }
    }

    /// Rows must not keep pictures alive that the cache has dropped.
    fn forget_thumbnails(&self) {
        let state = self.state.borrow();
        let (first, count) = self.visible.get();
        for (index, entry) in state.shown.iter().enumerate() {
            if (first..first + count).contains(&index) || entry.kind != listing::Kind::Image {
                continue;
            }
            if let Some(mut row) = self.rows.row_data(index)
                && row.thumbnail.size().width > 0
                && self.thumbnails.get(&thumbnail_key(entry)).is_none()
            {
                row.thumbnail = Default::default();
                self.rows.set_row_data(index, row);
            }
        }
    }

    fn sort_by(&self, by: SortBy) {
        let sort = match by {
            SortBy::Name => Sort::Name,
            SortBy::Size => Sort::Size,
            SortBy::Modified => Sort::Modified,
        };
        let descending = {
            let state = &mut *self.state.borrow_mut();
            state.descending = state.sort == sort && !state.descending;
            state.sort = sort;
            listing::sort(&mut state.all, sort, state.descending);
            state.descending
        };
        self.window.set_sort(by);
        self.window.set_descending(descending);
        self.show();
    }

    fn toggle_grid(&self) {
        let grid = !self.window.get_grid();
        self.window.set_grid(grid);
        self.save_config(|config| config.files.grid = grid);
        self.show();
    }

    fn select_only(&self, index: Option<usize>) {
        {
            let state = &mut *self.state.borrow_mut();
            state.selected = index
                .and_then(|i| state.shown.get(i))
                .map(|e| e.path.clone())
                .into_iter()
                .collect();
            (state.cursor, state.anchor) = (index, index);
        }
        self.update_marks();
    }

    /// Puts the cursor somewhere without touching the selection.
    fn move_to(&self, index: usize) {
        {
            let mut state = self.state.borrow_mut();
            (state.cursor, state.anchor) = (Some(index), Some(index));
        }
        self.update_status();
    }

    fn select(&self, index: usize, ctrl: bool, shift: bool) {
        if !ctrl && !shift {
            return self.select_only(Some(index));
        }
        {
            let state = &mut *self.state.borrow_mut();
            let Some(entry) = state.shown.get(index) else { return };
            state.cursor = Some(index);
            if shift {
                let anchor = *state.anchor.get_or_insert(index);
                let range = anchor.min(index)..=anchor.max(index).min(state.shown.len() - 1);
                if !ctrl {
                    state.selected.clear();
                }
                state.selected.extend(state.shown[range].iter().map(|e| e.path.clone()));
            } else {
                state.anchor = Some(index);
                if !state.selected.remove(&entry.path) {
                    state.selected.insert(entry.path.clone());
                }
            }
        }
        self.update_marks();
    }

    /// The selection in the order on screen.
    fn chosen(&self) -> Vec<Entry> {
        let state = self.state.borrow();
        state.all.iter().filter(|e| state.selected.contains(&e.path)).cloned().collect()
    }

    fn chosen_paths(&self) -> Vec<PathBuf> {
        self.chosen().into_iter().map(|e| e.path).collect()
    }

    // --- Keyboard ---

    fn key(&self, text: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
        let Some(c) = text.chars().next() else { return false };
        let is = |key: Key| c == char::from(key);
        let rtl = locale::current(&self.config.borrow()).rtl;
        if alt {
            match () {
                _ if is(Key::Return) => self.act(Action::Properties),
                _ if is(Key::UpArrow) => self.up(),
                _ if is(Key::LeftArrow) => self.travel(!rtl),
                _ if is(Key::RightArrow) => self.travel(rtl),
                _ => return false,
            }
            return true;
        }
        if self.move_cursor(c, ctrl, shift, rtl) {
            return true;
        }
        if ctrl {
            match (keys::latin(text).as_str(), shift) {
                ("c", false) => self.act(Action::Copy),
                ("x", false) => self.act(Action::Cut),
                ("v", false) => self.act(Action::Paste),
                ("a", false) => self.act(Action::SelectAll),
                ("h", false) => self.act(Action::Hidden),
                ("l", false) => self.window.invoke_edit_path(),
                ("f", false) => self.window.invoke_start_filter(),
                ("r", false) => self.act(Action::Refresh),
                ("n", true) => self.act(Action::NewFolder),
                ("n", false) => {
                    let dir = self.state.borrow().dir.clone();
                    self.spawn(&["rde-files".into(), dir.into()]);
                }
                ("w" | "q", false) => drop(slint::quit_event_loop()),
                _ => return false,
            }
            return true;
        }
        match () {
            _ if is(Key::Return) => self.act(Action::Open),
            _ if is(Key::Backspace) => self.up(),
            _ if is(Key::Delete) && shift => self.act(Action::Delete),
            _ if is(Key::Delete) => self.act(Action::Trash),
            _ if is(Key::F2) => self.act(Action::Rename),
            _ if is(Key::F5) => self.act(Action::Refresh),
            _ if is(Key::Escape) => self.select_only(None),
            // Slint gives special keys control or private use characters.
            _ if !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c) => self.type_ahead(c),
            _ => return false,
        }
        true
    }

    fn move_cursor(&self, c: char, ctrl: bool, shift: bool, rtl: bool) -> bool {
        let (length, cursor) = {
            let state = self.state.borrow();
            (state.shown.len() as i64, state.cursor)
        };
        let (columns, page) = (self.window.get_columns() as i64, self.window.get_page() as i64);
        let is = |key: Key| c == char::from(key);
        let sideways = if rtl { -1 } else { 1 };
        let step = match () {
            _ if is(Key::UpArrow) => -columns,
            _ if is(Key::DownArrow) => columns,
            _ if is(Key::LeftArrow) && columns > 1 => -sideways,
            _ if is(Key::RightArrow) && columns > 1 => sideways,
            _ if is(Key::PageUp) => -page,
            _ if is(Key::PageDown) => page,
            _ if is(Key::Home) => -length,
            _ if is(Key::End) => length,
            _ => return false,
        };
        if length == 0 {
            return true;
        }
        let index = match cursor {
            None if is(Key::End) => length - 1,
            None => 0,
            Some(old) => {
                let new = old as i64 + step;
                // Arrows stay put at the edges instead of jumping to a corner.
                if step.abs() == columns && !(0..length).contains(&new) {
                    old as i64
                } else {
                    new.clamp(0, length - 1)
                }
            }
        } as usize;
        if ctrl && !shift {
            self.state.borrow_mut().cursor = Some(index);
            self.update_status();
        } else {
            self.select(index, false, shift);
        }
        self.window.invoke_reveal(index as i32);
        true
    }

    /// Jumps to the first name that starts with what is being typed. Space alone
    /// marks the item under the cursor.
    fn type_ahead(&self, c: char) {
        let found = {
            let state = &mut *self.state.borrow_mut();
            let recent = state.typed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
            if !recent {
                state.typed.clear();
            }
            if c == ' ' && state.typed.is_empty() {
                Err(state.cursor)
            } else {
                state.typed.extend(c.to_lowercase());
                state.typed_at = Some(Instant::now());
                let typed = &state.typed;
                Ok(state.shown.iter().position(|e| e.name.to_lowercase().starts_with(typed)))
            }
        };
        match found {
            Ok(Some(index)) => {
                self.select_only(Some(index));
                self.window.invoke_reveal(index as i32);
            }
            Err(Some(index)) => self.select(index, true, false),
            _ => {}
        }
    }

    // --- Places and drives ---

    fn update_places(&self) {
        let sides: Vec<Side> = {
            let state = &mut *self.state.borrow_mut();
            let mut places = vec![(Place::Home, xdg::home())];
            places.extend(user_dirs().into_iter().map(|dir| (Place::Folder, dir)));
            places.push((Place::Trash, trash::files_dir()));
            places.push((Place::Computer, "/".into()));
            let fixed = places.len();
            for drive in &state.drives {
                places.push((Place::Drive, drive.mounted_at.clone().unwrap_or_default()));
            }
            state.places = places;
            let sides = state.places.iter().enumerate();
            sides
                .map(|(i, (place, path))| {
                    let drive = i.checked_sub(fixed).map(|i| &state.drives[i]);
                    Side {
                        place: *place,
                        name: drive.map_or_else(|| file_name(path), |d| d.label.as_str().into()),
                        current: *path == state.dir,
                        mounted: drive.is_some_and(|d| d.mounted_at.is_some()),
                    }
                })
                .collect()
        };
        self.window.set_places(model(sides));
    }

    /// The drive behind a row of the side bar.
    fn drive(&self, index: usize) -> Option<Drive> {
        let state = self.state.borrow();
        let first = state.places.len() - state.drives.len();
        state.drives.get(index.checked_sub(first)?).cloned()
    }

    fn place(&self, index: usize) {
        match self.drive(index) {
            Some(Drive { mounted_at: None, object, label }) => {
                std::thread::spawn(move || {
                    let result = drives::mount(&object);
                    post(move |app| match result {
                        Ok(path) => app.go(path),
                        Err(error) => app.drive_problem(&label, &error),
                    });
                });
            }
            _ => {
                let path = self.state.borrow().places.get(index).map(|p| p.1.clone());
                if let Some(path) = path {
                    self.go(path);
                }
            }
        }
    }

    fn unmount(&self, index: usize) {
        let Some(drive) = self.drive(index) else { return };
        let inside =
            drive.mounted_at.as_ref().is_some_and(|at| self.state.borrow().dir.starts_with(at));
        if inside {
            self.go(xdg::home());
        }
        std::thread::spawn(move || {
            if let Err(error) = drives::unmount(&drive.object) {
                post(move |app| app.drive_problem(&drive.label, &error));
            }
        });
    }

    fn drive_problem(&self, label: &str, error: &zbus::Error) {
        // udisks explains itself, for example "target is busy".
        let detail = match error {
            zbus::Error::MethodError(_, Some(text), _) => text.clone(),
            other => other.to_string(),
        };
        self.problems(vec![Problem {
            name: label.into(),
            reason: Reason::Other,
            detail: detail.into(),
        }]);
    }

    // --- Actions ---

    fn act(&self, action: Action) {
        let in_trash = self.window.get_in_trash();
        let chosen = !self.state.borrow().selected.is_empty();
        match action {
            Action::Open if chosen => self.open(),
            Action::OpenWith if chosen => self.open_with(),
            Action::Copy if chosen && !in_trash => self.shelve(false),
            Action::Cut if chosen && !in_trash => self.shelve(true),
            Action::Paste if !in_trash => self.paste(),
            Action::Rename if !in_trash => {
                if let [entry] = &self.chosen()[..] {
                    let stem =
                        if entry.is_dir() { &entry.name } else { ops::split_name(&entry.name).0 };
                    self.window.set_dialog_stem(stem.len() as i32);
                    self.window.set_dialog_name(entry.name.as_str().into());
                    self.window.set_name_taken(false);
                    self.state.borrow_mut().targets = vec![entry.path.clone()];
                    self.window.set_dialog(Shown::Rename);
                }
            }
            Action::NewFolder if !in_trash => {
                let name = self.window.invoke_text_new_folder();
                self.window.set_dialog_stem(name.len() as i32);
                self.window.set_dialog_name(name);
                self.window.set_name_taken(false);
                self.window.set_dialog(Shown::NewFolder);
            }
            Action::Trash if chosen && !in_trash => self.start(Job::Trash(self.chosen_paths())),
            Action::Trash | Action::Delete if chosen => self.confirm_delete(self.chosen_paths()),
            Action::Restore if chosen && in_trash => self.start(Job::Restore(self.chosen_paths())),
            Action::EmptyTrash if in_trash => {
                // Hidden files too, whatever the list shows.
                let everything = std::fs::read_dir(trash::files_dir())
                    .map(|dir| dir.flatten().map(|e| e.path()).collect::<Vec<_>>())
                    .unwrap_or_default();
                if !everything.is_empty() {
                    self.confirm_delete(everything);
                }
            }
            Action::Properties => self.show_properties(),
            Action::SelectAll => {
                {
                    let state = &mut *self.state.borrow_mut();
                    state.selected = state.shown.iter().map(|e| e.path.clone()).collect();
                }
                self.update_marks();
            }
            Action::Terminal => {
                let dir = self.state.borrow().dir.clone();
                let args = ["rde-terminal".into(), "--working-directory".into(), dir.into()];
                self.spawn(&args);
            }
            Action::Hidden => {
                let hidden = !self.state.borrow().hidden;
                self.state.borrow_mut().hidden = hidden;
                self.window.set_hidden_shown(hidden);
                self.save_config(|config| config.files.show_hidden = hidden);
                self.reload();
            }
            Action::Refresh => self.reload(),
            _ => {}
        }
    }

    fn confirm_delete(&self, paths: Vec<PathBuf>) {
        self.window.set_delete_count(paths.len() as i32);
        self.window.set_dialog_name(paths.first().map(|p| file_name(p)).unwrap_or_default());
        self.state.borrow_mut().targets = paths;
        self.window.set_dialog(Shown::Delete);
    }

    fn shelve(&self, cut: bool) {
        let shelf = Shelf { cut, paths: self.chosen_paths() };
        match shelf.save() {
            Ok(()) => self.state.borrow_mut().shelf = shelf,
            Err(error) => log!("cannot remember the files: {error}"),
        }
        self.update_marks();
    }

    fn paste(&self) {
        let Shelf { cut, paths: sources } = Shelf::load();
        if sources.is_empty() {
            return;
        }
        let target = self.state.borrow().dir.clone();
        if cut {
            // Moved files are gone from their old place, so only once.
            if let Err(error) = Shelf::default().save() {
                log!("cannot forget the files: {error}");
            }
            self.start(Job::Move { sources, target });
        } else {
            self.start(Job::Copy { sources, target });
        }
    }

    fn name_chosen(&self, name: &str) {
        let window = &self.window;
        if name.is_empty() {
            return;
        }
        let renaming = window.get_dialog() == Shown::Rename;
        let (dir, old) = {
            let state = self.state.borrow();
            (state.dir.clone(), state.targets.first().cloned())
        };
        let target = dir.join(name);
        let result = if name.contains('/') || name == "." || name == ".." {
            Err(io::ErrorKind::InvalidFilename.into())
        } else if !renaming {
            std::fs::create_dir(&target)
        } else if let Some(old) = old.filter(|old| *old != target) {
            rename(&old, &target)
        } else {
            Ok(())
        };
        match result {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                window.set_name_taken(true);
            }
            result => {
                self.close_dialog();
                match result {
                    Ok(()) => {
                        self.state.borrow_mut().select_next = vec![target];
                        self.reload();
                    }
                    Err(error) => self.problems(vec![problem(&target, &error, false)]),
                }
            }
        }
    }

    // --- Opening ---

    fn open(&self) {
        let chosen = self.chosen();
        if self.window.get_in_trash() {
            return self.show_properties();
        }
        if let [entry] = &chosen[..]
            && entry.is_dir()
        {
            return self.go(entry.path.clone());
        }
        let programs = desktop::all(locale::current(&self.config.borrow()));
        let mut groups: Vec<(&Program, Vec<PathBuf>)> = Vec::new();
        let mut problems = Vec::new();
        for entry in &chosen {
            if entry.is_dir() {
                self.spawn(&["rde-files".into(), entry.path.clone().into()]);
                continue;
            }
            let mime = TYPES.of_file(&entry.path);
            let Some(program) = mime::apps_for(&mime, &programs).first().copied() else {
                if chosen.len() == 1 {
                    return self.open_with();
                }
                let reason = Reason::NoProgram;
                problems.push(Problem {
                    name: entry.name.as_str().into(),
                    reason,
                    ..Default::default()
                });
                continue;
            };
            match groups.iter_mut().find(|(p, _)| p.id == program.id) {
                Some((_, files)) => files.push(entry.path.clone()),
                None => groups.push((program, vec![entry.path.clone()])),
            }
        }
        for (program, files) in groups {
            self.launch(program, &files);
        }
        if !problems.is_empty() {
            self.problems(problems);
        }
    }

    fn launch(&self, program: &Program, files: &[PathBuf]) {
        let many = program.exec.contains("%F") || program.exec.contains("%U");
        for files in files.chunks(if many { files.len().max(1) } else { 1 }) {
            if let Err(error) = desktop::launch(program, files) {
                return self.problems(vec![problem(Path::new(&program.name), &error, false)]);
            }
        }
    }

    fn spawn(&self, args: &[OsString]) {
        if let Err(error) = desktop::spawn(args) {
            self.problems(vec![problem(Path::new(&args[0]), &error, false)]);
        }
    }

    fn open_with(&self) {
        let chosen = self.chosen();
        let Some(first) = chosen.first() else { return };
        let mime = TYPES.of_file(&first.path);
        let all = desktop::all(locale::current(&self.config.borrow()));
        let suggested: Vec<Program> = mime::apps_for(&mime, &all).into_iter().cloned().collect();
        let count = suggested.len();
        let others =
            all.iter().filter(|p| !p.hidden && !suggested.iter().any(|s| s.id == p.id)).cloned();
        let programs: Vec<Program> = suggested.iter().cloned().chain(others).collect();
        self.window.set_programs(model(
            programs
                .iter()
                .enumerate()
                .map(|(i, p)| Suggestion { name: p.name.as_str().into(), suggested: i < count }),
        ));
        self.window.set_dialog_name(first.name.as_str().into());
        {
            let mut state = self.state.borrow_mut();
            state.targets = chosen.iter().map(|e| e.path.clone()).collect();
            state.programs = programs;
            state.mime = mime;
        }
        self.window.set_dialog(Shown::OpenWith);
    }

    fn program_chosen(&self, index: usize, always: bool) {
        let (programs, files, mime) = {
            let mut state = self.state.borrow_mut();
            (
                std::mem::take(&mut state.programs),
                std::mem::take(&mut state.targets),
                std::mem::take(&mut state.mime),
            )
        };
        self.close_dialog();
        let Some(program) = programs.get(index) else { return };
        if always && let Err(error) = mime::set_default(&mime, &program.id) {
            log!("cannot save the default program: {error}");
        }
        self.launch(program, &files);
    }

    // --- Properties ---

    fn show_properties(&self) {
        let mut chosen = self.chosen();
        if chosen.is_empty() {
            let dir = self.state.borrow().dir.clone();
            chosen.extend(Entry::read(dir, &TYPES).ok());
        }
        let Some(first) = chosen.first() else { return };
        let meta = std::fs::symlink_metadata(&first.path).ok();
        let modified = time::local(first.modified);
        let clock = modified.clock(self.config.borrow().panel.clock_24h);
        let location = if trash::holds(&first.path) {
            trash::origin(&first.path)
        } else {
            Some(first.path.clone())
        };
        let parent = location.as_deref().and_then(Path::parent);
        let properties = Properties {
            name: first.name.as_str().into(),
            count: chosen.len() as i32,
            type_name: if first.is_dir() { "".into() } else { TYPES.of_file(&first.path).into() },
            folder: first.is_dir(),
            location: parent.map(text).unwrap_or_default(),
            size: "".into(),
            counting: true,
            modified: slint::format!("{} {clock}", modified.date()),
            permissions: meta
                .as_ref()
                .map(|m| permissions(m.permissions().mode()).into())
                .unwrap_or_default(),
            owner: meta.map(|m| user_name(m.uid()).into()).unwrap_or_default(),
            target: std::fs::read_link(&first.path).map(|t| text(&t)).unwrap_or_default(),
        };
        self.window.set_properties(properties);
        self.window.set_dialog(Shown::Properties);
        let paths: Vec<PathBuf> = chosen.into_iter().map(|e| e.path).collect();
        self.state.borrow_mut().targets = paths.clone();
        std::thread::spawn(move || {
            let size = paths.iter().map(|p| ops::tree_size(p)).sum();
            post(move |app| {
                // The dialog may show something else by now.
                if app.state.borrow().targets == paths {
                    let mut properties = app.window.get_properties();
                    properties.size = listing::format_size(size).into();
                    properties.counting = false;
                    app.window.set_properties(properties);
                }
            });
        });
    }

    // --- Dialogs ---

    fn when_free(&self, show: impl FnOnce(&App) + 'static) {
        if self.window.get_dialog() == Shown::None {
            show(self);
        } else {
            self.waiting.borrow_mut().push_back(Box::new(show));
        }
    }

    fn close_dialog(&self) {
        self.window.set_dialog(Shown::None);
        let next = self.waiting.borrow_mut().pop_front();
        if let Some(show) = next {
            show(self);
        }
    }

    fn problems(&self, problems: Vec<Problem>) {
        self.when_free(move |app| {
            app.window.set_problems(model(problems));
            app.window.set_dialog(Shown::Problems);
        });
    }

    // --- Long operations ---

    /// One operation at a time: parallel ones only make a slow disk slower.
    fn start(&self, job: Job) {
        {
            let mut state = self.state.borrow_mut();
            if state.running.is_some() {
                state.jobs.push_back(job);
                return;
            }
            let (replies, answers) = channel();
            let cancel = Arc::new(AtomicBool::new(false));
            state.running = Some(Running { replies, cancel: cancel.clone() });
            let trashing = matches!(job, Job::Trash(_));
            self.window.set_work(match &job {
                Job::Copy { .. } => Work::Copying,
                Job::Move { .. } | Job::Restore(_) => Work::Moving,
                Job::Trash(_) | Job::Delete(_) => Work::Deleting,
            });
            let report = move |report| post(move |app| app.report(report, trashing));
            std::thread::spawn(move || Worker::new(report, answers, cancel).run(job));
        }
        self.window.set_progress(0.0);
        self.window.set_progress_name("".into());
        self.window.set_busy(true);
    }

    fn report(&self, report: Report, trashing: bool) {
        match report {
            Report::Progress { done, total, name } => {
                self.window.set_progress((done as f64 / total.max(1) as f64) as f32);
                self.window.set_progress_name(name.into());
            }
            Report::Conflict { name, both_folders } => self.when_free(move |app| {
                app.window.set_dialog_name(name.into());
                app.window.set_conflict_folders(both_folders);
                app.window.set_dialog(Shown::Conflict);
            }),
            Report::Finished { errors } => {
                let next = {
                    let mut state = self.state.borrow_mut();
                    state.running = None;
                    state.jobs.pop_front()
                };
                self.window.set_busy(false);
                self.reload();
                if !errors.is_empty() {
                    let problems =
                        errors.iter().map(|(path, error)| problem(path, error, trashing));
                    self.problems(problems.collect());
                }
                if let Some(job) = next {
                    self.start(job);
                }
            }
        }
    }
}

fn problem(path: &Path, error: &io::Error, trashing: bool) -> Problem {
    let reason = match error.kind() {
        io::ErrorKind::PermissionDenied => Reason::Denied,
        io::ErrorKind::AlreadyExists | io::ErrorKind::IsADirectory => Reason::Exists,
        io::ErrorKind::NotFound => Reason::Missing,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Reason::Full,
        io::ErrorKind::ReadOnlyFilesystem => Reason::ReadOnly,
        io::ErrorKind::InvalidInput => Reason::IntoItself,
        io::ErrorKind::InvalidFilename => Reason::BadName,
        io::ErrorKind::Unsupported if trashing => Reason::NoTrash,
        io::ErrorKind::Unsupported => Reason::Special,
        _ => Reason::Other,
    };
    Problem { name: file_name(path), reason, detail: error.to_string().into() }
}

/// Never replaces an existing file.
fn rename(old: &Path, new: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    match renameat_with(CWD, old, CWD, new, RenameFlags::NOREPLACE) {
        // Not every file system knows the flag, FAT on old kernels for one.
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS) => {
            // Changing only the case finds the file itself there.
            let same = |a: &std::fs::Metadata, b: std::fs::Metadata| {
                (a.dev(), a.ino()) == (b.dev(), b.ino())
            };
            match std::fs::symlink_metadata(new) {
                Ok(there) if !same(&there, std::fs::symlink_metadata(old)?) => {
                    Err(io::ErrorKind::AlreadyExists.into())
                }
                _ => std::fs::rename(old, new),
            }
        }
        result => Ok(result?),
    }
}

fn thumbnail_key(entry: &Entry) -> Thumbnail {
    (entry.path.clone(), entry.modified)
}

fn text(path: &Path) -> SharedString {
    path.to_string_lossy().as_ref().into()
}

fn file_name(path: &Path) -> SharedString {
    text(Path::new(path.file_name().unwrap_or(path.as_os_str())))
}

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

/// Resolves `.` and `..` by text, so that links keep the name the user knows.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()),
            part => out.push(part),
        }
    }
    out
}

/// One name per folder from the root to `dir`.
fn crumbs(dir: &Path) -> Vec<SharedString> {
    let mut names: Vec<SharedString> = dir.ancestors().map(file_name).collect();
    names.reverse();
    names
}

/// Folders from `user-dirs.dirs` that exist; the names there are already in the
/// user's language.
fn user_dirs() -> Vec<PathBuf> {
    let text = std::fs::read_to_string(xdg::config_home().join("user-dirs.dirs"));
    let mut dirs = parse_user_dirs(&text.unwrap_or_default(), &xdg::home());
    if dirs.is_empty() {
        let names = ["Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos"];
        dirs = names.map(|name| xdg::home().join(name)).into();
    }
    dirs.retain(|dir| dir.is_dir());
    dirs
}

fn parse_user_dirs(text: &str, home: &Path) -> Vec<PathBuf> {
    const SHOWN: [&str; 6] = ["DESKTOP", "DOCUMENTS", "DOWNLOAD", "MUSIC", "PICTURES", "VIDEOS"];
    let find = |name: &str| {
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
    };
    SHOWN.iter().filter_map(|name| find(name)).collect()
}

fn permissions(mode: u32) -> String {
    (0..9).map(|i| if mode & (0o400 >> i) != 0 { ['r', 'w', 'x'][i % 3] } else { '-' }).collect()
}

fn user_name(uid: u32) -> String {
    let id = uid.to_string();
    let users = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let name = users.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        (fields.nth(1)? == id).then(|| name.to_string())
    });
    name.unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(normalize(Path::new("/a/./b/../c/")), Path::new("/a/c"));
        assert_eq!(normalize(Path::new("/..")), Path::new("/"));
        assert_eq!(crumbs(Path::new("/a/b")), ["/", "a", "b"]);
    }

    #[test]
    fn user_directories() {
        let text = "# x\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\nXDG_MUSIC_DIR=\"$HOME/\"\n\
                    XDG_VIDEOS_DIR=\"/data/v\"\n";
        let dirs = parse_user_dirs(text, Path::new("/home/x"));
        assert_eq!(dirs, [Path::new("/home/x/Téléchargements"), Path::new("/data/v")]);
    }

    #[test]
    fn mode() {
        assert_eq!(permissions(0o100754), "rwxr-xr--");
    }

    #[test]
    fn renaming_never_replaces() {
        let dir = crate::test_dir("rename");
        std::fs::write(dir.join("a"), "a").unwrap();
        std::fs::write(dir.join("b"), "b").unwrap();
        let error = rename(&dir.join("a"), &dir.join("b")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        rename(&dir.join("a"), &dir.join("c")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("c")).unwrap(), "a");
    }
}
