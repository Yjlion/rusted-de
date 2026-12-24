//! Image viewer.

use crate::{Chooser, ViewerNote as Note, ViewerWindow, chooser, common, themed};
use rde_common::config::Config;
use rde_common::{log, sort::natural, xdg};
use rde_picture::{Budget, Problem};
use slint::{ComponentHandle, Global, Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const TYPES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "svgz"];

struct App {
    window: ViewerWindow,
    path: RefCell<Option<PathBuf>>,
    /// Only the newest request counts.
    generation: Cell<u64>,
    turns: Cell<u32>,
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
    let window = ViewerWindow::new()?;
    slint::set_xdg_app_id("rde-viewer")?;
    let config = Config::load();
    themed!(&window, &config);
    window.set_menu_bar(config.menu_bar.viewer);
    let app = Rc::new(App {
        window,
        path: RefCell::default(),
        generation: Cell::new(0),
        turns: Cell::new(0),
    });
    APP.set(Some(app.clone()));
    let window = &app.window;
    window.on_step(|by| with(|app| app.step(by as isize)));
    window.on_rotate(|| {
        with(|app| {
            app.turns.set((app.turns.get() + 1) % 4);
            app.rotate();
        })
    });
    window.on_open(|| with(App::choose));
    window.on_menu_bar_switched(|shown| common::save_settings(|c| c.menu_bar.viewer = shown));
    window.on_quit(|| with(|app| common::close(&app.window)));
    window.on_set_wallpaper(|| with(App::set_wallpaper));
    window.on_toggle_full(|| {
        with(|app| {
            let full = !app.window.get_full();
            app.window.set_full(full);
            app.window.window().set_fullscreen(full);
        })
    });
    if let Some(argument) = arguments.first() {
        app.show(common::path_argument(argument));
    }
    common::on_settings(|config| {
        with(|app| {
            themed!(&app.window, &config);
            app.window.set_menu_bar(config.menu_bar.viewer);
        })
    });
    Ok(app.window.run()?)
}

fn is_picture(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    TYPES.iter().any(|known| extension.eq_ignore_ascii_case(known))
}

fn is_drawing(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))
}

/// The other pictures in the folder of this one, in the order Files shows them.
fn neighbours(path: &Path) -> Vec<PathBuf> {
    let dir = path.parent().unwrap_or(Path::new("/"));
    let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p == path || is_picture(p) && !name(p).starts_with('.'))
        .collect();
    found.sort_by(|a, b| natural(&name(a), &name(b)));
    found
}

/// A quarter turn clockwise at a time.
fn turn(from: &SharedPixelBuffer<Rgba8Pixel>) -> SharedPixelBuffer<Rgba8Pixel> {
    let (w, h) = (from.width() as usize, from.height() as usize);
    let mut to = SharedPixelBuffer::new(h as u32, w as u32);
    let (source, target) = (from.as_slice(), to.make_mut_slice());
    for (y, row) in source.chunks_exact(w.max(1)).enumerate() {
        for (x, pixel) in row.iter().enumerate() {
            target[x * h + h - 1 - y] = *pixel;
        }
    }
    to
}

impl App {
    fn choose(&self) {
        let path = self.path.borrow();
        let dir = path.as_deref().and_then(Path::parent);
        let dir = dir.map_or_else(|| xdg::user_dir("PICTURES"), Path::to_path_buf);
        let chooser = Global::<ViewerWindow>::as_weak(&self.window.global::<Chooser>());
        chooser::open(chooser, &dir, None, is_picture, |path| {
            with(|app| {
                app.show(path);
                app.window.invoke_reset();
            })
        });
    }

    fn step(&self, by: isize) {
        let Some(path) = self.path.borrow().clone() else { return };
        // Read again each time: pictures come and go.
        let all = neighbours(&path);
        let index = all.iter().position(|p| *p == path).unwrap_or(0) as isize;
        if all.len() > 1 {
            let next = (index + by).rem_euclid(all.len() as isize) as usize;
            self.show(all[next].clone());
        }
    }

    fn show(&self, path: PathBuf) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.turns.set(0);
        self.window
            .set_name(path.file_name().unwrap_or_default().to_string_lossy().as_ref().into());
        self.window.set_facts("".into());
        self.window.set_note(Note::Loading);
        // Two large pictures at once may be too much for the memory.
        self.window.set_picture(Image::default());
        self.window.invoke_reset();
        let all = neighbours(&path);
        self.window.set_several(all.len() > 1);
        let place = all.iter().position(|p| *p == path).map(|i| (i + 1, all.len()));
        *self.path.borrow_mut() = Some(path.clone());
        self.window.set_drawing(is_drawing(&path));
        if is_drawing(&path) {
            // Stays sharp at every size.
            match Image::load_from_path(&path) {
                Ok(image) => self.loaded(generation, Ok(image), place),
                Err(_) => self.loaded(generation, Err(Problem::Unreadable), place),
            }
            return;
        }
        let spawned = std::thread::Builder::new().spawn(move || {
            let pixels = rde_picture::load(&path, Budget::VIEW).map(|image| {
                let image = image.into_rgba8();
                let (w, h) = image.dimensions();
                SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(image.as_raw(), w, h)
            });
            let _ = slint::invoke_from_event_loop(move || {
                with(|app| app.loaded(generation, pixels.map(Image::from_rgba8), place))
            });
        });
        if let Err(error) = spawned {
            log!("cannot load the picture: {error}");
        }
    }

    fn loaded(
        &self,
        generation: u64,
        image: Result<Image, Problem>,
        place: Option<(usize, usize)>,
    ) {
        if self.generation.get() != generation {
            return;
        }
        match image {
            Ok(image) => {
                let size = image.size();
                let mut facts =
                    format!("{}   {} × {}", self.window.get_name(), size.width, size.height);
                if let Some((index, count)) = place.filter(|(_, count)| *count > 1) {
                    facts.push_str(&format!("   {index}/{count}"));
                }
                self.window.set_facts(facts.into());
                self.window.set_picture(image);
                self.window.set_note(Note::None);
            }
            Err(problem) => self.window.set_note(match problem {
                Problem::Missing => Note::Missing,
                Problem::TooLarge => Note::TooLarge,
                Problem::Unreadable => Note::Unreadable,
            }),
        }
    }

    /// Only the view turns, never the file.
    fn rotate(&self) {
        if let Some(pixels) = self.window.get_picture().to_rgba8() {
            self.window.set_picture(Image::from_rgba8(turn(&pixels)));
            self.window.invoke_reset();
        }
    }

    fn set_wallpaper(&self) {
        let Some(path) = self.path.borrow().clone() else { return };
        match Config::update(|config| config.appearance.wallpaper = Some(path)) {
            Ok(_) => self.window.set_note(Note::WallpaperSet),
            Err(error) => log!("cannot set the wallpaper: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning() {
        let pixel = |r| Rgba8Pixel { r, g: 0, b: 0, a: 255 };
        let from: Vec<_> = (1..=6).map(pixel).collect();
        // 1 2 3      4 1
        // 4 5 6  ->  5 2
        //            6 3
        let mut source = SharedPixelBuffer::new(3, 2);
        source.make_mut_slice().copy_from_slice(&from);
        let from = source;
        let to = turn(&from);
        assert_eq!((to.width(), to.height()), (2, 3));
        assert_eq!(to.as_slice().iter().map(|p| p.r).collect::<Vec<_>>(), [4, 1, 5, 2, 6, 3]);
        assert_eq!(turn(&turn(&turn(&to))).as_slice(), from.as_slice());
    }

    #[test]
    fn files() {
        assert!(is_picture(Path::new("/a/b.JPG")) && !is_picture(Path::new("/a/jpg")));
    }
}
