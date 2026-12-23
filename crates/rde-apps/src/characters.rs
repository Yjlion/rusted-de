//! Character picker: types characters that are not on the keyboard into other programs.

use crate::{CharactersWindow, common, themed};
use rde_common::config::{Config, write_atomic};
use rde_common::{log, xdg};
use rde_layer::{KeyboardInteractivity, Layer, LayerOptions};
use slint::{ComponentHandle, Timer};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

/// Made by `tools/characters.py`.
const DATA: &str = include_str!("../data/characters.txt");
const RECENT: usize = 40;
const FOUND: usize = 400;

/// Characters with their names, in the order of the groups.
struct Table(Vec<Vec<(&'static str, &'static str)>>);

impl Table {
    fn load() -> Self {
        let mut groups = Vec::new();
        for line in DATA.lines() {
            if line.starts_with("# ") && !line.contains("number sign") {
                groups.push(Vec::new());
            } else if let (Some(pair), Some(group)) = (line.split_once(' '), groups.last_mut()) {
                group.push(pair);
            }
        }
        Self(groups)
    }

    fn name(&self, text: &str) -> &'static str {
        self.0.iter().flatten().find(|(c, _)| *c == text).map_or("", |(_, name)| name)
    }

    /// Every word has to occur. Names that start with the first word come first.
    fn search(&self, query: &str) -> Vec<String> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let Some(first) = words.first() else { return Vec::new() };
        let mut found: Vec<(u8, usize, &str)> = Vec::new();
        // The character itself, or its number: U+20AC.
        let code = query.strip_prefix("u+").and_then(|hex| u32::from_str_radix(hex, 16).ok());
        let code = code.and_then(char::from_u32).map(String::from);
        for (c, name) in self.0.iter().flatten() {
            let rank = if *c == query || code.as_deref() == Some(*c) {
                0
            } else if !words.iter().all(|word| name.contains(word)) {
                continue;
            } else if name.split(' ').next() == Some(first) {
                1
            } else if name.split([' ', '-']).any(|part| part == *first) {
                2
            } else {
                3
            };
            // Some are in two groups.
            if !found.iter().any(|(_, _, known)| known == c) {
                found.push((rank, name.len(), c));
            }
        }
        // The plain ones have the short names.
        found.sort_by_key(|(rank, length, _)| (*rank, *length));
        found.iter().take(FOUND).map(|(_, _, c)| c.to_string()).collect()
    }
}

struct App {
    window: CharactersWindow,
    table: Table,
    recent: RefCell<Vec<String>>,
    shown: RefCell<Vec<String>>,
    group: Cell<usize>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

fn recent_file() -> PathBuf {
    xdg::data_home().join("rusted-de/characters")
}

pub fn run(_: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    rde_layer::init()?;
    // Above the other windows and without a place in the task bar, so that the window
    // that gets the character stays the active one.
    let options = LayerOptions {
        namespace: "rde-characters",
        layer: Layer::Top,
        fit_content: true,
        keyboard: KeyboardInteractivity::Exclusive,
        ..Default::default()
    };
    let window = rde_layer::create(options, CharactersWindow::new)?;
    themed!(&window, &Config::load());
    let recent = std::fs::read_to_string(recent_file()).unwrap_or_default();
    let recent: Vec<String> =
        recent.lines().filter(|l| !l.is_empty()).take(RECENT).map(String::from).collect();
    let app = Rc::new(App {
        window,
        table: Table::load(),
        group: Cell::new(usize::from(recent.is_empty())),
        recent: RefCell::new(recent),
        shown: RefCell::default(),
    });
    APP.set(Some(app.clone()));
    let window = &app.window;
    window.on_search(|text| {
        with(|app| {
            if text.trim().is_empty() {
                app.show_group();
            } else {
                app.show(app.table.search(&text), true);
            }
        })
    });
    window.on_choose_group(|index| {
        with(|app| {
            app.group.set(index as usize);
            app.window.invoke_begin();
            app.show_group();
        })
    });
    window.on_pointed(|text| with(|app| app.describe(&text)));
    window.on_pointed_at(|index| {
        with(|app| {
            if let Some(text) = app.shown.borrow().get(index as usize) {
                app.describe(text);
            }
        })
    });
    window.on_picked(|text| with(|app| app.pick(&text)));
    window.on_picked_at(|index| {
        with(|app| {
            let text = app.shown.borrow().get(index as usize).cloned();
            if let Some(text) = text {
                app.pick(&text);
            }
        })
    });
    window.on_copied(|text| {
        with(|app| {
            app.remember(&text);
            if let Err(error) = copy(&text) {
                log!("cannot copy: {error}");
            }
        });
        let _ = slint::quit_event_loop();
    });
    window.on_closed(|| {
        let _ = slint::quit_event_loop();
    });
    window.show()?;
    window.invoke_begin();
    // The width, and with it the number of columns, is known after the first layout.
    app.show_group();
    Timer::single_shot(Duration::from_millis(30), || with(App::show_group));
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// `wl-copy` stays behind to answer programs that paste; we do not have to.
fn copy(text: &str) -> std::io::Result<()> {
    let mut child = Command::new("wl-copy").stdin(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    child.wait().map(drop)
}

impl App {
    fn show_group(&self) {
        let group = self.group.get();
        let characters = match group.checked_sub(1) {
            None => self.recent.borrow().clone(),
            Some(index) => {
                let group = self.table.0.get(index);
                group.into_iter().flatten().map(|(c, _)| c.to_string()).collect()
            }
        };
        self.window.set_group(group as i32);
        self.show(characters, false);
    }

    fn show(&self, characters: Vec<String>, searching: bool) {
        let columns = self.window.get_columns().max(1) as usize;
        self.window.set_searching(searching);
        self.window.set_count(characters.len() as i32);
        self.window.invoke_to_top();
        self.window.set_rows(common::model(characters.chunks(columns).map(common::strings)));
        *self.shown.borrow_mut() = characters;
    }

    fn describe(&self, text: &str) {
        let code = text.chars().next().map_or(0, u32::from);
        self.window.set_name(format!("{text}  U+{code:04X}  {}", self.table.name(text)).into());
    }

    fn remember(&self, text: &str) {
        let mut recent = self.recent.borrow_mut();
        recent.retain(|known| known != text);
        recent.insert(0, text.into());
        recent.truncate(RECENT);
        if let Err(error) = write_atomic(&recent_file(), recent.join("\n").as_bytes()) {
            log!("cannot remember the character: {error}");
        }
    }

    fn pick(&self, text: &str) {
        self.remember(text);
        // Gives the keyboard back to the program that had it before.
        if let Err(error) = self.window.hide() {
            log!("{error}");
        }
        let text = text.to_string();
        Timer::single_shot(Duration::from_millis(120), move || {
            let Some(keyboard) = rde_layer::virtual_keyboard() else {
                log!("the compositor accepts no typing");
                let _ = slint::quit_event_loop();
                return;
            };
            if let Err(error) = keyboard.type_text(&text) {
                log!("cannot type: {error}");
            }
            // The program reads the key map after the keys arrived.
            Timer::single_shot(Duration::from_millis(150), move || {
                drop(keyboard);
                let _ = slint::quit_event_loop();
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data() {
        let table = Table::load();
        assert_eq!(table.0.len(), 11);
        assert!(table.0.iter().all(|group| group.len() > 10));
        for (c, name) in table.0.iter().flatten() {
            assert!(c.chars().count() == 1 && !name.is_empty(), "{c:?} {name}");
        }
        assert_eq!(table.name("#"), "number sign");
    }

    #[test]
    fn searching() {
        let table = Table::load();
        assert_eq!(table.search("euro sign")[0], "€");
        assert_eq!(table.search("U+20AC"), ["€"]);
        assert_eq!(table.search("€"), ["€"]);
        assert!(table.search("alef").contains(&"א".to_string()));
        assert!(table.search("rightwards arrow").contains(&"→".to_string()));
        assert!(table.search("no such thing").is_empty());
        assert!(table.search("  ").is_empty());
    }
}
