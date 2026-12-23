//! Finds, installs, removes and updates programs from Alpine and Flathub.

mod index;
mod run;

use crate::{
    Details, Offer, Page, Question, SoftwareNote as Note, SoftwareRow, SoftwareWindow, Source,
    Task, common, themed,
};
use index::{Entry, Index};
use rde_common::config::Config;
use rde_common::{desktop, locale, log, sort::natural, xdg};
use run::{Fail, Flatpak, Package, Scope};
use slint::{ComponentHandle, Image};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// Rows shown before "Show more".
const ROWS: usize = 60;
const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Main categories of the menu specification for each of ours, after "All".
const CATEGORIES: [&[&str]; 8] = [
    &["Network"],
    &["Office"],
    &["Graphics"],
    &["AudioVideo", "Audio", "Video"],
    &["Game"],
    &["Education", "Science"],
    &["Development"],
    &["Utility", "System", "Settings"],
];

/// What the threads find out.
#[derive(Default)]
struct Data {
    alpine: Option<Index>,
    flathub: Option<Index>,
    installed: HashMap<String, Package>,
    flatpaks: Vec<Flatpak>,
    world: HashSet<String>,
    /// Names and descriptions of every package, once somebody asked for them.
    everything: Vec<Package>,
}

/// One program, from one source or from both.
#[derive(Clone, Debug, Default, PartialEq)]
struct Program {
    alpine: Option<usize>,
    flathub: Option<usize>,
    /// A package without an entry in a catalogue.
    package: Option<String>,
}

impl Data {
    /// Everything on the computer; slow, for a thread.
    fn state(&mut self) {
        self.installed = run::installed_packages();
        self.world = run::world().into_iter().collect();
        self.flatpaks = if desktop::in_path("flatpak") { run::flatpaks() } else { Vec::new() };
    }

    fn entry(&self, program: &Program) -> Option<(&Index, &Entry)> {
        if let (Some(index), Some(at)) = (&self.alpine, program.alpine) {
            return Some((index, index.entries.get(at)?));
        }
        let (Some(index), Some(at)) = (&self.flathub, program.flathub) else { return None };
        Some((index, index.entries.get(at)?))
    }

    fn package_of<'a>(&'a self, program: &'a Program) -> Option<&'a str> {
        let entry = program.alpine.and_then(|at| self.alpine.as_ref()?.entries.get(at));
        entry.map(|entry| entry.package.as_str()).or(program.package.as_deref())
    }

    fn flatpak_of(&self, program: &Program) -> Option<&str> {
        let entry = program.flathub.and_then(|at| self.flathub.as_ref()?.entries.get(at))?;
        Some(&entry.package)
    }

    fn is_installed(&self, program: &Program) -> bool {
        self.package_of(program).is_some_and(|name| self.installed.contains_key(name))
            || self.flatpak_of(program).is_some_and(|id| self.flatpaks.iter().any(|f| f.id == id))
    }

    /// Both catalogues as one list. The same program in both is one entry.
    fn programs(&self) -> Vec<Program> {
        let mut programs = Vec::new();
        let mut known = HashMap::new();
        for (at, entry) in self.alpine.iter().flat_map(|i| i.entries.iter()).enumerate() {
            known.insert(entry.id.as_str(), programs.len());
            programs.push(Program { alpine: Some(at), ..Default::default() });
        }
        for (at, entry) in self.flathub.iter().flat_map(|i| i.entries.iter()).enumerate() {
            match known.get(entry.id.as_str()) {
                Some(place) => programs[*place].flathub = Some(at),
                None => programs.push(Program { flathub: Some(at), ..Default::default() }),
            }
        }
        programs
    }

    /// Lower is better; `None` if a word is missing.
    fn rank(&self, program: &Program, words: &[String]) -> Option<u8> {
        let (name, summary, other) = match self.entry(program) {
            Some((_, e)) => (e.name.as_str(), e.summary.as_str(), e.package.as_str()),
            None => {
                let name = program.package.as_deref()?;
                let known = self.everything.iter().find(|p| p.name == name);
                (name, known.map_or("", |p| p.description.as_str()), "")
            }
        };
        rank(&[name, other, summary], words)
    }
}

/// Every word has to be somewhere; the best place of the first one counts.
fn rank(texts: &[&str], words: &[String]) -> Option<u8> {
    let texts: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
    if !words.iter().all(|word| texts.iter().any(|text| text.contains(word.as_str()))) {
        return None;
    }
    let first = words.first()?;
    Some(match texts.as_slice() {
        [name, ..] if name == first => 0,
        [name, ..] if name.starts_with(first.as_str()) => 1,
        [name, ..] if name.contains(first.as_str()) => 2,
        _ => 3,
    })
}

fn size(bytes: u64) -> String {
    match bytes as f64 {
        b if b < 1e6 => format!("{:.0} KB", (b / 1e3).ceil()),
        b if b < 1e9 => format!("{:.0} MB", b / 1e6),
        b => format!("{:.1} GB", b / 1e9),
    }
}

/// What to do once the question is answered with yes.
#[derive(Clone)]
enum Pending {
    AddPackage(String),
    RemovePackage(String),
    InstallFlatpak(Scope, String),
    RemoveFlatpak(Scope, String),
    AddFlathub(Scope, Option<String>),
    Upgrade,
}

struct App {
    window: SoftwareWindow,
    language: String,
    data: RefCell<Data>,
    /// In the order on screen, all of them.
    shown: RefCell<Vec<Program>>,
    limit: Cell<usize>,
    category: Cell<usize>,
    words: RefCell<Vec<String>>,
    open: RefCell<Option<Program>>,
    offers: RefCell<Vec<(Source, String)>>,
    updates: RefCell<Vec<Flatpak>>,
    pending: RefCell<Option<Pending>>,
    icons: RefCell<HashMap<PathBuf, Image>>,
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

/// Works on a thread, then goes on in the window.
fn work<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(&App, T) + Send + 'static,
) {
    let spawned = std::thread::Builder::new().spawn(move || {
        let result = job();
        post(move |app| then(app, result));
    });
    if let Err(error) = spawned {
        log!("cannot start a thread: {error}");
    }
}

fn show_progress(part: f32) {
    post(move |app| app.window.set_progress(part));
}

fn scope_of(source: Source) -> Option<Scope> {
    match source {
        Source::ForMe => Some(Scope::User),
        Source::ForEverybody => Some(Scope::System),
        _ => None,
    }
}

fn source_of(scope: Scope) -> Source {
    if scope == Scope::User { Source::ForMe } else { Source::ForEverybody }
}

/// Remembers whether Flatpaks were last installed for everybody.
fn choice_file() -> PathBuf {
    xdg::data_home().join("rusted-de/flatpak-for-all")
}

fn open_catalogues(language: &str) -> (Option<Index>, Option<Index>) {
    let open = |name: &str, file: PathBuf| match Index::open(name, &file, language) {
        Ok(index) => Some(index),
        Err(error) => {
            if file.exists() {
                log!("cannot read the catalogue {name}: {error}");
            }
            None
        }
    };
    let alpine = open("alpine", run::alpine_catalogue().0);
    (alpine, run::flathub_catalogue().and_then(|(file, _)| open("flathub", file)))
}

pub fn run(_: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let config = Config::load();
    let window = SoftwareWindow::new()?;
    slint::set_xdg_app_id("rde-software")?;
    themed!(&window, &config);
    let app = Rc::new(App {
        window,
        language: locale::current(&config).code.into(),
        data: RefCell::default(),
        shown: RefCell::default(),
        limit: Cell::new(ROWS),
        category: Cell::new(0),
        words: RefCell::default(),
        open: RefCell::default(),
        offers: RefCell::default(),
        updates: RefCell::default(),
        pending: RefCell::default(),
        icons: RefCell::default(),
    });
    APP.set(Some(app.clone()));
    app.connect();
    app.window.set_live(run::live_system());
    app.window.set_flatpak(desktop::in_path("flatpak"));
    app.window.invoke_focus_search();
    app.start();
    common::on_settings(|config| with(|app| themed!(&app.window, &config)));
    Ok(app.window.run()?)
}

/// A program can bring dozens of libraries along; their names would only frighten.
fn some<S: AsRef<str>>(names: &[S]) -> String {
    let shown: Vec<&str> = names.iter().take(6).map(AsRef::as_ref).collect();
    shown.join(", ") + if names.len() > shown.len() { " …" } else { "" }
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_go(|page| {
            with(|app| {
                app.close_details();
                app.window.set_page(page);
                app.list();
            })
        });
        window.on_choose_category(|index| {
            with(|app| {
                app.category.set(index as usize);
                app.window.set_category(index);
                app.list();
            })
        });
        window.on_search(|text| {
            with(|app| {
                let words = text.to_lowercase().split_whitespace().map(String::from).collect();
                *app.words.borrow_mut() = words;
                let searching = !app.words.borrow().is_empty();
                app.window.set_searching(searching);
                if searching && app.window.get_page() == Page::Updates {
                    app.window.set_page(Page::Discover);
                }
                app.close_details();
                app.list();
            })
        });
        window.on_show_all(|all| with(|app| app.show_all(all)));
        window.on_show_more(|| {
            with(|app| {
                app.limit.set(app.limit.get() + 2 * ROWS);
                app.fill();
            })
        });
        window.on_open_details(|index| {
            with(|app| {
                let program = app.shown.borrow().get(index as usize).cloned();
                if let Some(program) = program {
                    app.show_details(program);
                }
            })
        });
        window.on_close_details(|| with(App::close_details));
        window.on_install(|| with(App::install));
        window.on_remove(|| with(App::remove));
        window.on_launch(|| with(App::launch));
        window.on_open_homepage(|| {
            with(|app| {
                let page = app.window.get_details().homepage;
                // Whatever a catalogue says, only web pages are opened.
                if (page.starts_with("https://") || page.starts_with("http://"))
                    && let Err(error) = desktop::spawn(&["xdg-open", page.as_str()])
                {
                    log!("cannot open {page}: {error}");
                }
            })
        });
        window.on_refresh(|| with(App::check_updates));
        window.on_update(|index| {
            with(|app| {
                let update = app.updates.borrow().get(index as usize).cloned();
                if let Some(update) = update {
                    app.change(Task::Updating, &update.name, move || {
                        run::change_flatpak("update", update.scope, Some(&update.id), show_progress)
                    });
                }
            })
        });
        window.on_update_system(|| with(App::ask_upgrade));
        window.on_update_everything(|| {
            with(|app| {
                if app.window.get_system_updates() > 0 {
                    app.ask_upgrade();
                } else {
                    app.update_flatpaks();
                }
            })
        });
        window.on_add_flathub(|| {
            with(|app| app.ask(Question::AddFlathub, "", Pending::AddFlathub(Scope::User, None)))
        });
        window.on_answered(|yes| {
            with(|app| {
                app.window.set_question(Question::None);
                let pending = app.pending.borrow_mut().take();
                if let Some(pending) = pending.filter(|_| yes) {
                    app.act(pending);
                }
            })
        });
        window.on_close_note(|| with(|app| app.window.set_note(Note::None)));
    }

    // --- Gathering ---

    /// Shows what is on the disk, then fetches the catalogue if it is old.
    fn start(&self) {
        self.begin(Task::Looking, "");
        let language = self.language.clone();
        work(
            move || {
                let mut data = Data::default();
                (data.alpine, data.flathub) = open_catalogues(&language);
                data.state();
                let file = run::alpine_catalogue().0;
                let age = file.metadata().and_then(|m| m.modified()).ok();
                let age = age.and_then(|time| time.elapsed().ok());
                (data, age.is_none_or(|age| age > WEEK))
            },
            |app, (data, old)| {
                app.set_data(data);
                app.end();
                app.list();
                if old {
                    app.fetch_catalogue();
                }
            },
        );
    }

    fn set_data(&self, data: Data) {
        self.window.set_flathub(data.flathub.is_some());
        *self.data.borrow_mut() = data;
        self.window.set_free_space(size(run::free_space()).into());
    }

    fn fetch_catalogue(&self) {
        self.begin(Task::Catalogue, "");
        let language = self.language.clone();
        work(
            move || {
                let result = run::fetch_alpine_catalogue();
                for scope in [Scope::User, Scope::System] {
                    if desktop::in_path("flatpak") && run::has_flathub(scope) {
                        let _ = run::refresh_flathub(scope);
                    }
                }
                (result, open_catalogues(&language))
            },
            |app, (result, (alpine, flathub))| {
                app.end();
                app.window.set_flathub(flathub.is_some());
                {
                    let mut data = app.data.borrow_mut();
                    if result.is_err() && alpine.is_none() {
                        app.window.set_note(Note::Offline);
                    }
                    (data.alpine, data.flathub) = (alpine, flathub);
                }
                app.icons.borrow_mut().clear();
                // The numbers of the entries have changed.
                app.close_details();
                app.list();
            },
        );
    }

    fn show_all(&self, all: bool) {
        if !all || !self.data.borrow().everything.is_empty() {
            if !all {
                self.data.borrow_mut().everything = Vec::new();
            }
            self.list();
            return;
        }
        self.begin(Task::Looking, "");
        work(run::all_packages, |app, packages| {
            app.data.borrow_mut().everything = packages;
            app.end();
            app.list();
        });
    }

    // --- Lists ---

    fn list(&self) {
        self.limit.set(ROWS);
        if self.window.get_page() == Page::Updates {
            self.fill_updates();
            return;
        }
        let shown = {
            let data = self.data.borrow();
            let words = self.words.borrow();
            let installed_only = self.window.get_page() == Page::Installed;
            let mut programs = data.programs();
            if self.window.get_all_packages() && (installed_only || !words.is_empty()) {
                let known: HashSet<String> = programs
                    .iter()
                    .filter_map(|program| data.package_of(program).map(String::from))
                    .collect();
                let others: Vec<Program> = data
                    .everything
                    .iter()
                    .filter(|package| !known.contains(&package.name))
                    .filter(|package| !installed_only || data.world.contains(&package.name))
                    .filter(|package| {
                        words.is_empty()
                            || rank(&[&package.name, "", &package.description], &words).is_some()
                    })
                    .map(|p| Program { package: Some(p.name.clone()), ..Default::default() })
                    .collect();
                programs.extend(others);
            }
            if installed_only {
                programs.retain(|program| data.is_installed(program));
            }
            let category = self.category.get().checked_sub(1).filter(|_| !installed_only);
            if let Some(wanted) =
                category.and_then(|c| CATEGORIES.get(c)).filter(|_| words.is_empty())
            {
                programs.retain(|program| {
                    data.entry(program).is_some_and(|(_, entry)| {
                        entry.categories.iter().any(|c| wanted.contains(&c.as_str()))
                    })
                });
            }
            let mut ranked: Vec<(u8, String, Program)> = programs
                .into_iter()
                .filter_map(|program| {
                    let rank = if words.is_empty() { 0 } else { data.rank(&program, &words)? };
                    let name = match data.entry(&program) {
                        Some((_, entry)) => entry.name.clone(),
                        None => program.package.clone().unwrap_or_default(),
                    };
                    // Programs with a window before the rest.
                    let rank = rank * 2 + u8::from(program.package.is_some());
                    Some((rank, name, program))
                })
                .collect();
            ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| natural(&a.1, &b.1)));
            ranked.into_iter().map(|(_, _, program)| program).collect()
        };
        *self.shown.borrow_mut() = shown;
        self.fill();
    }

    fn fill(&self) {
        let shown = self.shown.borrow();
        let data = self.data.borrow();
        let rows: Vec<SoftwareRow> = shown
            .iter()
            .take(self.limit.get())
            .enumerate()
            .map(|(index, program)| {
                let (name, summary) = match data.entry(program) {
                    Some((_, entry)) => (entry.name.clone(), entry.summary.clone()),
                    None => {
                        let name = program.package.clone().unwrap_or_default();
                        let known = data.everything.iter().find(|p| p.name == name);
                        (name, known.map(|p| p.description.clone()).unwrap_or_default())
                    }
                };
                SoftwareRow {
                    index: index as i32,
                    name: name.into(),
                    summary: summary.into(),
                    icon: self.icon(&data, program),
                    source: match (program.alpine.is_some(), program.flathub.is_some()) {
                        (true, true) => Source::Both,
                        (false, true) => Source::Flathub,
                        _ => Source::Alpine,
                    },
                    installed: data.is_installed(program),
                    version: "".into(),
                }
            })
            .collect();
        self.window.set_more(rows.len() < shown.len());
        self.window.set_rows(common::model(rows));
    }

    fn fill_updates(&self) {
        let updates = self.updates.borrow();
        let rows: Vec<SoftwareRow> = updates
            .iter()
            .enumerate()
            .map(|(index, update)| SoftwareRow {
                index: index as i32,
                name: update.name.as_str().into(),
                source: source_of(update.scope),
                version: update.version.as_str().into(),
                ..Default::default()
            })
            .collect();
        self.window.set_more(false);
        self.window.set_rows(common::model(rows));
    }

    fn icon(&self, data: &Data, program: &Program) -> Image {
        let Some((_, entry)) = data.entry(program) else { return Image::default() };
        if entry.icon.is_empty() || entry.icon.contains('/') {
            return Image::default();
        }
        let dir = match program.alpine {
            Some(_) => Some(run::alpine_catalogue().1),
            None => run::flathub_catalogue().map(|(_, icons)| icons),
        };
        let Some(path) = dir.map(|dir| dir.join(&entry.icon)) else { return Image::default() };
        let mut icons = self.icons.borrow_mut();
        icons
            .entry(path)
            .or_insert_with_key(|path| Image::load_from_path(path).unwrap_or_default())
            .clone()
    }

    // --- One program ---

    fn show_details(&self, program: Program) {
        {
            let data = self.data.borrow();
            let mut details = Details { icon: self.icon(&data, &program), ..Default::default() };
            if let Some((index, entry)) = data.entry(&program) {
                details.name = entry.name.as_str().into();
                details.developer = entry.developer.as_str().into();
                details.summary = entry.summary.as_str().into();
                details.license = entry.license.as_str().into();
                details.homepage = entry.homepage.as_str().into();
                details.description = index.description(entry).into();
            } else if let Some(name) = &program.package {
                details.name = name.as_str().into();
            }
            details.can_open = self.app_of(&data, &program).is_some();

            let mut offers = Vec::new();
            let mut names = Vec::new();
            if let Some(name) = data.package_of(&program) {
                let installed = data.installed.get(name);
                offers.push(Offer {
                    source: Source::Alpine,
                    installed: installed.is_some(),
                    version: installed.map_or("", |p| p.version.as_str()).into(),
                    size: installed.map_or(String::new(), |p| size(p.size)).into(),
                });
                names.push((Source::Alpine, name.to_string()));
                // The version and size in the repository, which take a moment.
                let name = name.to_string();
                work(
                    move || run::packages(&[&name]).pop(),
                    |app, package| {
                        if let Some(package) = package {
                            app.add_facts(&package);
                        }
                    },
                );
            }
            if let Some(id) = data.flatpak_of(&program) {
                let everybody = choice_file().exists();
                let scopes = [Scope::User, Scope::System];
                for scope in scopes {
                    let installed = data.flatpaks.iter().find(|f| f.id == id && f.scope == scope);
                    offers.push(Offer {
                        source: source_of(scope),
                        installed: installed.is_some(),
                        version: installed.map_or("", |f| f.version.as_str()).into(),
                        size: installed.map_or("", |f| f.size.as_str()).into(),
                    });
                    names.push((source_of(scope), id.to_string()));
                }
                if everybody {
                    // The remembered choice comes first.
                    let last = offers.len();
                    offers.swap(last - 1, last - 2);
                    names.swap(last - 1, last - 2);
                }
            }
            let first = offers.iter().position(|offer| offer.installed).unwrap_or(0);
            self.window.set_details(details);
            self.window.set_offer(first as i32);
            self.window.set_offers(common::model(offers));
            *self.offers.borrow_mut() = names;
        }
        *self.open.borrow_mut() = Some(program);
        self.window.set_showing_details(true);
    }

    fn add_facts(&self, package: &Package) {
        use slint::Model;
        let ours = self
            .offers
            .borrow()
            .iter()
            .position(|(source, name)| *source == Source::Alpine && *name == package.name);
        let Some(at) = ours else { return };
        let offers = self.window.get_offers();
        if let Some(mut offer) = offers.row_data(at).filter(|offer| !offer.installed) {
            offer.version = package.version.as_str().into();
            offer.size = size(package.size).into();
            offers.set_row_data(at, offer);
        }
        let mut details = self.window.get_details();
        if details.summary.is_empty() {
            details.summary = package.description.as_str().into();
            details.license = package.license.as_str().into();
            details.homepage = package.url.as_str().into();
            self.window.set_details(details);
        }
    }

    fn close_details(&self) {
        self.window.set_showing_details(false);
        *self.open.borrow_mut() = None;
    }

    /// The desktop entry that belongs to a program.
    fn app_of(&self, data: &Data, program: &Program) -> Option<desktop::App> {
        if !data.is_installed(program) {
            return None;
        }
        let (_, entry) = data.entry(program)?;
        let apps = desktop::all(locale::find(&self.language));
        apps.into_iter().find(|app| app.id == entry.id || app.id == entry.package)
    }

    fn launch(&self) {
        let app = {
            let data = self.data.borrow();
            let open = self.open.borrow();
            open.as_ref().and_then(|program| self.app_of(&data, program))
        };
        if let Some(app) = app
            && let Err(error) = desktop::launch(&app, &[])
        {
            log!("cannot start {}: {error}", app.id);
        }
    }

    // --- Changes ---

    fn begin(&self, task: Task, name: &str) {
        self.window.set_note(Note::None);
        self.window.set_progress(-1.0);
        self.window.set_task_name(name.into());
        self.window.set_task(task);
    }

    fn end(&self) {
        self.window.set_task(Task::None);
        self.window.set_free_space(size(run::free_space()).into());
    }

    fn fail(&self, fail: Fail) {
        match fail {
            Fail::Refused => self.window.set_note(Note::Refused),
            Fail::Said(text) => {
                self.window.set_detail(text.into());
                self.window.set_note(Note::Failed);
            }
        }
    }

    fn ask(&self, question: Question, name: &str, pending: Pending) {
        self.ask_with(question, name, pending, 0, "");
    }

    fn ask_with(&self, question: Question, name: &str, pending: Pending, count: usize, more: &str) {
        *self.pending.borrow_mut() = Some(pending);
        self.window.set_question_name(name.into());
        self.window.set_question_count(count as i32);
        self.window.set_question_others(more.into());
        self.window.set_question(question);
    }

    fn chosen(&self) -> Option<(Source, String)> {
        self.offers.borrow().get(self.window.get_offer() as usize).cloned()
    }

    fn install(&self) {
        let Some((source, name)) = self.chosen() else { return };
        let title = self.window.get_details().name;
        let Some(scope) = scope_of(source) else {
            self.plan(name, true);
            return;
        };
        let file = choice_file();
        let saved = if scope == Scope::System {
            rde_common::config::write_atomic(&file, b"")
        } else {
            fs::remove_file(&file).or_else(|error| match error.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            })
        };
        if let Err(error) = saved {
            log!("cannot remember the choice: {error}");
        }
        self.begin(Task::Looking, "");
        work(
            move || run::has_flathub(scope),
            move |app, known| {
                app.end();
                if known {
                    let pending = Pending::InstallFlatpak(scope, name);
                    app.ask(Question::Install, &title, pending);
                } else {
                    app.ask(Question::AddFlathub, "", Pending::AddFlathub(scope, Some(name)));
                }
            },
        );
    }

    fn remove(&self) {
        let Some((source, name)) = self.chosen() else { return };
        let title = self.window.get_details().name;
        match scope_of(source) {
            Some(scope) => {
                self.ask(Question::Remove, &title, Pending::RemoveFlatpak(scope, name));
            }
            None if rde_packages::needed(&name) => {
                self.window.set_detail(name.into());
                self.window.set_note(Note::Needed);
            }
            None => self.plan(name, false),
        }
    }

    /// Finds out what else apk would do, then asks.
    fn plan(&self, name: String, install: bool) {
        self.begin(Task::Looking, "");
        let package = name.clone();
        work(
            move || run::simulate(&[if install { "add" } else { "del" }, &package]),
            move |app, plan| {
                app.end();
                let plan = match plan {
                    Ok(plan) => plan,
                    // Never fetched on this computer, or long ago.
                    Err(fail) => return app.fail(fail),
                };
                if let Some(needed) = plan.harms() {
                    app.window.set_detail(needed.into());
                    app.window.set_note(Note::Needed);
                    return;
                }
                let title = app.window.get_details().name;
                let others: Vec<&str> =
                    plan.removed.iter().map(String::as_str).filter(|n| *n != name).collect();
                let others = some(&others);
                if install {
                    let count = plan.installed.iter().filter(|n| **n != name).count();
                    let pending = Pending::AddPackage(name.clone());
                    app.ask_with(Question::Install, &title, pending, count, &others);
                } else if !plan.removed.contains(&name) {
                    app.window.set_detail(title);
                    app.window.set_note(Note::Required);
                } else {
                    let pending = Pending::RemovePackage(name.clone());
                    app.ask_with(Question::Remove, &title, pending, 0, &others);
                }
            },
        );
    }

    fn act(&self, pending: Pending) {
        let title = self.window.get_details().name;
        match pending {
            Pending::AddPackage(name) => self.change(Task::Installing, &title, move || {
                run::change_packages(&["add", &name], show_progress)
            }),
            Pending::RemovePackage(name) => self.change(Task::Removing, &title, move || {
                run::change_packages(&["remove", &name], show_progress)
            }),
            Pending::InstallFlatpak(scope, id) => {
                self.change(Task::Installing, &title, move || {
                    run::change_flatpak("install", scope, Some(&id), show_progress)
                });
            }
            Pending::RemoveFlatpak(scope, id) => self.change(Task::Removing, &title, move || {
                run::change_flatpak("uninstall", scope, Some(&id), show_progress)?;
                run::remove_unused(scope);
                Ok(())
            }),
            Pending::AddFlathub(scope, then) => {
                self.begin(Task::Catalogue, "");
                work(
                    move || {
                        run::add_flathub(scope)?;
                        run::refresh_flathub(scope)
                    },
                    move |app, result| {
                        app.end();
                        match (result, then) {
                            (Err(fail), _) => app.fail(fail),
                            (Ok(()), Some(id)) => {
                                app.window.set_flathub(true);
                                let title = app.window.get_details().name;
                                let pending = Pending::InstallFlatpak(scope, id);
                                app.ask(Question::Install, &title, pending);
                            }
                            (Ok(()), None) => app.start(),
                        }
                    },
                );
            }
            Pending::Upgrade => {
                let flatpaks = self.updates.borrow().clone();
                self.change(Task::Updating, "", move || {
                    run::change_packages(&["upgrade"], show_progress)?;
                    update_all(&flatpaks)
                });
            }
        }
    }

    /// Runs something that changes the computer, then looks at the result.
    fn change(
        &self,
        task: Task,
        name: &str,
        job: impl FnOnce() -> Result<(), Fail> + Send + 'static,
    ) {
        if self.window.get_task() != Task::None {
            return;
        }
        self.begin(task, name);
        let updating = task == Task::Updating;
        work(
            move || {
                let result = job();
                let mut data = Data::default();
                data.state();
                (result, data, updating.then(find_updates))
            },
            |app, (result, new, updates)| {
                {
                    let mut data = app.data.borrow_mut();
                    data.installed = new.installed;
                    data.flatpaks = new.flatpaks;
                    data.world = new.world;
                }
                app.end();
                if let Some(updates) = updates {
                    app.set_updates(updates);
                }
                if let Err(fail) = result {
                    app.fail(fail);
                }
                let open = app.open.borrow().clone();
                if app.window.get_page() == Page::Updates {
                    app.fill_updates();
                } else {
                    app.fill();
                }
                if let Some(program) = open {
                    app.show_details(program);
                }
            },
        );
    }

    // --- Updates ---

    fn check_updates(&self) {
        self.begin(Task::Looking, "");
        work(
            || {
                let result = run::change_packages(&["refresh"], |_| {});
                (result, find_updates())
            },
            |app, (result, updates)| {
                app.end();
                if let Err(fail) = result {
                    app.fail(fail);
                }
                app.set_updates(updates);
                app.fill_updates();
            },
        );
    }

    fn set_updates(&self, (system, flatpaks): (usize, Vec<Flatpak>)) {
        self.window.set_system_updates(system as i32);
        self.window.set_checked_updates(true);
        *self.updates.borrow_mut() = flatpaks;
    }

    fn ask_upgrade(&self) {
        self.begin(Task::Looking, "");
        work(
            || run::simulate(&["upgrade"]),
            |app, plan| {
                app.end();
                let plan = match plan {
                    Ok(plan) => plan,
                    Err(fail) => return app.fail(fail),
                };
                if let Some(needed) = plan.harms() {
                    app.window.set_detail(needed.into());
                    app.window.set_note(Note::Needed);
                    return;
                }
                let count = plan.changed.len() + plan.installed.len();
                let others = some(&plan.removed);
                app.ask_with(Question::UpdateSystem, "", Pending::Upgrade, count, &others);
            },
        );
    }

    fn update_flatpaks(&self) {
        let flatpaks = self.updates.borrow().clone();
        self.change(Task::Updating, "", move || update_all(&flatpaks));
    }
}

fn update_all(flatpaks: &[Flatpak]) -> Result<(), Fail> {
    for scope in [Scope::User, Scope::System] {
        if flatpaks.iter().any(|flatpak| flatpak.scope == scope) {
            run::change_flatpak("update", scope, None, show_progress)?;
        }
    }
    Ok(())
}

/// Packages of Alpine as a number, and the Flatpaks.
fn find_updates() -> (usize, Vec<Flatpak>) {
    let system = run::simulate(&["upgrade"]).map_or(0, |plan| plan.changed.len());
    let mut flatpaks = Vec::new();
    if desktop::in_path("flatpak") {
        for scope in [Scope::User, Scope::System] {
            if run::has_flathub(scope) {
                flatpaks.extend(run::flatpak_updates(scope));
            }
        }
    }
    (system, flatpaks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_match_first() {
        let words = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(rank(&["GIMP", "gimp", "Edit pictures"], &words("gimp")), Some(0));
        assert_eq!(rank(&["Gimp Help", "", ""], &words("gimp")), Some(1));
        assert_eq!(rank(&["The Gimp", "", ""], &words("gimp")), Some(2));
        assert_eq!(rank(&["Paint", "", "like gimp"], &words("gimp")), Some(3));
        assert_eq!(rank(&["Paint", "", "like gimp"], &words("paint gimp")), Some(0));
        assert_eq!(rank(&["Paint", "", ""], &words("gimp")), None);
    }

    #[test]
    fn both_sources_are_one_program() {
        let entry = |id: &str, package: &str| Entry {
            id: id.into(),
            package: package.into(),
            name: id.into(),
            ..Default::default()
        };
        let index = |entries| Some(Index::for_test(entries));
        let mut data = Data {
            alpine: index(vec![entry("org.a", "a"), entry("org.b", "b")]),
            flathub: index(vec![entry("org.b", "org.b"), entry("org.c", "org.c")]),
            ..Default::default()
        };
        let programs = data.programs();
        assert_eq!(programs.len(), 3);
        assert_eq!((programs[1].alpine, programs[1].flathub), (Some(1), Some(0)));
        assert_eq!(data.package_of(&programs[1]), Some("b"));
        assert_eq!(data.flatpak_of(&programs[1]), Some("org.b"));
        assert_eq!(data.package_of(&programs[2]), None);
        assert!(!data.is_installed(&programs[2]));
        data.installed.insert("b".into(), Package::default());
        assert!(data.is_installed(&programs[1]));
    }

    #[test]
    fn sizes() {
        assert_eq!((size(1), size(2_500_000)), ("1 KB".into(), "2 MB".into()));
        assert_eq!(size(1_500_000_000), "1.5 GB");
    }
}
