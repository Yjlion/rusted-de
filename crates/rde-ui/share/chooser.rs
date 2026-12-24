//! The dialog for opening and saving files. Every program that uses it takes this file into
//! its own crate, because the types of its window are made there.

use crate::{Chooser, ChooserRow, common};
use rde_common::{sort::natural, xdg};
use slint::Weak;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

type Chosen = Box<dyn Fn(PathBuf)>;
type Filter = fn(&Path) -> bool;

struct Dialog {
    dir: PathBuf,
    rows: Vec<(PathBuf, bool)>,
    places: Vec<PathBuf>,
    filter: Filter,
    chosen: Chosen,
    /// Named once already, so the user knows that it exists.
    warned: Option<PathBuf>,
}

thread_local! {
    static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
}

/// Shows the dialog in the window `weak` belongs to. With a `name` it asks where to save.
pub fn open(
    weak: Weak<Chooser<'static>>,
    dir: &Path,
    name: Option<&str>,
    filter: Filter,
    chosen: impl Fn(PathBuf) + 'static,
) {
    let Some(global) = weak.upgrade() else { return };
    let mut places = vec![xdg::home()];
    places.extend(xdg::user_dirs());
    global.set_places(common::strings(places.iter().map(|place| title(place))));
    global.set_saving(name.is_some());
    global.set_name(name.unwrap_or_default().into());
    let dir = if dir.is_dir() { dir.into() } else { xdg::home() };
    DIALOG.set(Some(Dialog {
        dir,
        rows: Vec::new(),
        places,
        filter,
        chosen: Box::new(chosen),
        warned: None,
    }));
    connect(&global, weak);
    fill(&global);
    global.set_shown(true);
}

fn title(place: &Path) -> String {
    place.file_name().unwrap_or(place.as_os_str()).to_string_lossy().into_owned()
}

fn connect(global: &Chooser<'static>, weak: Weak<Chooser<'static>>) {
    let with = move |action: &dyn Fn(&Chooser<'static>)| {
        if let Some(global) = weak.upgrade() {
            action(&global);
        }
    };
    global.on_up({
        let with = with.clone();
        move || {
            with(&|global| {
                let parent =
                    DIALOG.with_borrow(|d| d.as_ref()?.dir.parent().map(Path::to_path_buf));
                if let Some(parent) = parent {
                    enter(global, parent);
                }
            })
        }
    });
    global.on_place({
        let with = with.clone();
        move |index| {
            with(&|global| {
                let place = DIALOG.with_borrow(|d| d.as_ref()?.places.get(index as usize).cloned());
                if let Some(place) = place {
                    enter(global, place);
                }
            })
        }
    });
    global.on_activate({
        let with = with.clone();
        move |index| {
            with(&|global| {
                let row = DIALOG.with_borrow(|d| d.as_ref()?.rows.get(index as usize).cloned());
                match row {
                    Some((path, true)) => enter(global, path),
                    Some((path, false)) if global.get_saving() => {
                        accept(global, &title(&path));
                    }
                    Some((path, false)) => finish(global, path),
                    None => {}
                }
            })
        }
    });
    global.on_accept({
        let with = with.clone();
        move |name| with(&|global| accept(global, &name))
    });
    global.on_cancel(move || {
        with(&|global| {
            global.set_shown(false);
            DIALOG.set(None);
        })
    });
}

fn enter(global: &Chooser<'static>, dir: PathBuf) {
    DIALOG.with_borrow_mut(|dialog| {
        if let Some(dialog) = dialog {
            dialog.dir = dir;
            dialog.warned = None;
        }
    });
    fill(global);
}

fn fill(global: &Chooser<'static>) {
    DIALOG.with_borrow_mut(|dialog| {
        let Some(dialog) = dialog else { return };
        let entries = std::fs::read_dir(&dialog.dir);
        global.set_failed(entries.is_err());
        dialog.rows = entries
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !entry.file_name().as_encoded_bytes().starts_with(b"."))
            .map(|entry| (entry.path(), entry.path().is_dir()))
            .filter(|(path, folder)| *folder || (dialog.filter)(path))
            .collect();
        dialog.rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| natural(&title(&a.0), &title(&b.0))));
        global.set_rows(common::model(
            dialog
                .rows
                .iter()
                .map(|(p, folder)| ChooserRow { name: title(p).into(), folder: *folder }),
        ));
        global.set_folder(dialog.dir.to_string_lossy().as_ref().into());
        global.set_selected(-1);
        global.set_exists(false);
    });
}

fn accept(global: &Chooser<'static>, name: &str) {
    if name.is_empty() {
        return;
    }
    let path = DIALOG.with_borrow_mut(|dialog| {
        let dialog = dialog.as_mut()?;
        let path = dialog.dir.join(name);
        // Replacing something takes a second click.
        if path.exists() && !path.is_dir() && dialog.warned.as_ref() != Some(&path) {
            dialog.warned = Some(path);
            return None;
        }
        Some(path)
    });
    match path {
        Some(path) if path.is_dir() => {
            enter(global, path);
            global.set_name("".into());
        }
        Some(path) => finish(global, path),
        None => {
            global.set_name(name.into());
            global.set_exists(true);
        }
    }
}

fn finish(global: &Chooser<'static>, path: PathBuf) {
    global.set_shown(false);
    if let Some(dialog) = DIALOG.take() {
        (dialog.chosen)(path);
    }
}
