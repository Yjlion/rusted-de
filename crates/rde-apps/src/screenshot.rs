//! Takes pictures of the screen. `grim` grabs the pixels; everything else happens here.

use crate::{
    Chooser, ScreenshotWindow, ShotNote as Note, ShotPage as Page, chooser, common, themed,
};
use rde_common::config::Config;
use rde_common::{log, time, xdg};
use slint::{ComponentHandle, Global, Image, Rgb8Pixel, SharedPixelBuffer, Timer};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

type Pixels = SharedPixelBuffer<Rgb8Pixel>;

/// Until our own window has disappeared from the screen.
const HIDING: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Screen,
    Window,
    Area,
}

struct App {
    window: ScreenshotWindow,
    /// All that was taken, also after an area has been cut out of it.
    whole: RefCell<Option<Pixels>>,
    /// What the preview shows.
    part: RefCell<Option<Pixels>>,
    /// Chosen for `Save as`, so that the next picture starts there.
    dir: RefCell<PathBuf>,
    after: Cell<What>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

fn quit() {
    let _ = slint::quit_event_loop();
}

pub fn run(arguments: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let what = match arguments.first().map(|a| a.to_string_lossy()).as_deref() {
        None => None,
        Some("screen") => Some(What::Screen),
        Some("window") => Some(What::Window),
        Some("area") => Some(What::Area),
        Some(_) => return Err("the argument can be screen, window or area".into()),
    };
    // Before anything of ours can be in the picture.
    let pixels = what.map(|what| capture(what, false));
    let window = ScreenshotWindow::new()?;
    slint::set_xdg_app_id("rde-screenshot")?;
    themed!(&window, &Config::load());
    let app = Rc::new(App {
        window,
        whole: RefCell::default(),
        part: RefCell::default(),
        dir: RefCell::new(xdg::user_dir("PICTURES")),
        after: Cell::new(what.unwrap_or(What::Screen)),
    });
    APP.set(Some(app.clone()));
    app.connect();
    match pixels {
        Some(pixels) => app.taken(pixels),
        None => app.window.show()?,
    }
    common::on_settings(|config| with(|app| themed!(&app.window, &config)));
    // The window goes away while a picture is taken, which must not end the program.
    Ok(slint::run_event_loop_until_quit()?)
}

fn capture(what: What, pointer: bool) -> Result<Pixels, Box<dyn Error>> {
    let mut grim = Command::new("grim");
    grim.args(["-t", "ppm"]);
    if pointer {
        grim.arg("-c");
    }
    if what == What::Window {
        // Without one there is still the screen.
        if let Some(window) = rde_layer::active_window()? {
            grim.args(["-T", &window]);
        }
    }
    let output = grim.arg("-").output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    parse_ppm(&output.stdout).ok_or_else(|| "grim sent no picture".into())
}

/// `P6`, width, height and 255 as text, and then three bytes for every pixel.
fn parse_ppm(bytes: &[u8]) -> Option<Pixels> {
    let mut rest = bytes;
    let mut word = || {
        let start = rest.iter().position(|b| !b.is_ascii_whitespace())?;
        let length = rest[start..].iter().position(u8::is_ascii_whitespace)?;
        let word = std::str::from_utf8(&rest[start..start + length]).ok()?;
        rest = &rest[start + length + 1..];
        Some(word)
    };
    if word()? != "P6" {
        return None;
    }
    let (width, height) = (word()?.parse::<u32>().ok()?, word()?.parse::<u32>().ok()?);
    if word()? != "255" || width == 0 || height == 0 {
        return None;
    }
    let length = (width as usize).checked_mul(height as usize)?.checked_mul(3)?;
    Some(Pixels::clone_from_slice(rest.get(..length)?, width, height))
}

/// The part of a picture inside a box, which may reach over its edges.
fn cut(from: &Pixels, x: f32, y: f32, w: f32, h: f32) -> Option<Pixels> {
    let side = |start: f32, length: f32, most: u32| {
        let first = start.round().clamp(0.0, most as f32) as usize;
        let last = (start + length).round().clamp(0.0, most as f32) as usize;
        (first < last).then_some(first..last)
    };
    let (columns, rows) = (side(x, w, from.width())?, side(y, h, from.height())?);
    let mut to = Pixels::new(columns.len() as u32, rows.len() as u32);
    let lines = from.as_slice().chunks_exact(from.width() as usize);
    let wanted = lines.skip(rows.start).take(rows.len());
    for (new, old) in to.make_mut_slice().chunks_exact_mut(columns.len()).zip(wanted) {
        new.copy_from_slice(&old[columns.clone()]);
    }
    Some(to)
}

/// A name that is not taken yet: `Screenshot 2026-12-23 17-08-54.png`.
fn free_name(dir: &Path, start: &str, now: &time::Local) -> String {
    // Some sticks do not allow colons.
    let clock = format!("{:02}-{:02}-{:02}", now.hour, now.minute, now.second);
    let base = format!("{start} {} {clock}", now.date());
    let numbered = (2..).map(|n| format!("{base} ({n}).png"));
    let mut names = std::iter::once(format!("{base}.png")).chain(numbered);
    names.find(|name| !dir.join(name).exists()).unwrap_or_default()
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_take(|what, wait, pointer| {
            let what = [What::Screen, What::Window, What::Area][what.clamp(0, 2) as usize];
            with(|app| {
                app.after.set(what);
                let _ = app.window.hide();
            });
            let wait = HIDING + Duration::from_secs(wait.max(0) as u64);
            Timer::single_shot(wait, move || with(|app| app.taken(capture(what, pointer))));
        });
        window.on_selected(|x, y, w, h| {
            with(|app| {
                let part = app.whole.borrow().as_ref().and_then(|whole| cut(whole, x, y, w, h));
                if part.is_some() {
                    app.part.replace(part);
                }
                app.preview();
            })
        });
        window.on_cancel_select(|| {
            with(|app| if app.part.borrow().is_some() { app.preview() } else { quit() })
        });
        window.on_select_again(|| with(App::select));
        window.on_save(|| {
            with(|app| {
                let dir = xdg::user_dir("PICTURES");
                let name = free_name(&dir, &app.window.get_file_name(), &time::now());
                app.save(dir.join(name));
            })
        });
        window.on_save_as(|| with(App::save_as));
        window.on_copy(|| with(App::copy));
        window.on_discard(quit);
        window.window().on_close_requested(|| {
            quit();
            slint::CloseRequestResponse::HideWindow
        });
    }

    fn taken(&self, pixels: Result<Pixels, Box<dyn Error>>) {
        self.part.take();
        match pixels {
            Ok(pixels) => {
                self.whole.replace(Some(pixels.clone()));
                if self.after.get() == What::Area {
                    self.select();
                } else {
                    self.part.replace(Some(pixels));
                    self.preview();
                }
            }
            Err(error) => {
                log!("cannot take a picture: {error}");
                self.window.set_page(Page::Start);
                self.window.set_note(Note::NotTaken);
            }
        }
        if let Err(error) = self.window.show() {
            log!("cannot show the window: {error}");
            quit();
        }
    }

    /// Draws a box on the picture, which covers the screen it was taken from.
    fn select(&self) {
        self.show_pixels(&self.whole);
        self.window.set_page(Page::Select);
        self.window.window().set_fullscreen(true);
        self.window.invoke_focus_keys();
    }

    fn preview(&self) {
        self.show_pixels(&self.part);
        self.window.set_note(Note::None);
        self.window.set_page(Page::Preview);
        let window = self.window.window();
        if window.is_fullscreen() {
            // The compositor would leave it as large as the screen. A new one is not.
            let _ = self.window.hide();
            window.set_fullscreen(false);
            window.set_size(slint::LogicalSize::new(640.0, 460.0));
            if let Err(error) = self.window.show() {
                log!("cannot show the window: {error}");
                quit();
            }
        }
        self.window.invoke_focus_keys();
    }

    fn show_pixels(&self, pixels: &RefCell<Option<Pixels>>) {
        if let Some(pixels) = pixels.borrow().clone() {
            self.window.set_picture(Image::from_rgb8(pixels));
        }
    }

    fn save_as(&self) {
        let chooser = Global::<ScreenshotWindow>::as_weak(&self.window.global::<Chooser>());
        let dir = self.dir.borrow().clone();
        let name = free_name(&dir, &self.window.get_file_name(), &time::now());
        let is_png = |path: &Path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
        chooser::open(chooser, &dir, Some(&name), is_png, |path| {
            with(|app| {
                if let Some(dir) = path.parent() {
                    app.dir.replace(dir.into());
                }
                app.window.invoke_focus_keys();
                app.save(path);
            })
        });
    }

    fn save(&self, path: PathBuf) {
        self.encode(move |bytes| {
            let bytes = bytes?;
            let dir = path.parent().unwrap_or(Path::new("/"));
            std::fs::create_dir_all(dir)?;
            // Another program never sees half a picture.
            rde_common::config::write_atomic(&path, &bytes)?;
            Ok((Note::Saved, dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into()))
        });
    }

    fn copy(&self) {
        self.encode(|bytes| {
            common::copy(Some("image/png"), &bytes?)?;
            Ok((Note::Copied, String::new()))
        });
    }

    /// Makes a file of the picture on a thread of its own: that takes a second on old
    /// computers. `then` runs there, too.
    fn encode(
        &self,
        then: impl FnOnce(io::Result<Vec<u8>>) -> io::Result<(Note, String)> + Send + 'static,
    ) {
        let Some(pixels) = self.part.borrow().clone() else { return };
        self.window.set_busy(true);
        let spawned = std::thread::Builder::new().spawn(move || {
            let bytes = rde_picture::png(pixels.as_bytes(), pixels.width(), pixels.height());
            let (note, detail) =
                then(bytes).unwrap_or_else(|error| (Note::NotSaved, error.to_string()));
            let _ = slint::invoke_from_event_loop(move || {
                with(|app| {
                    app.window.set_busy(false);
                    app.window.set_note(note);
                    app.window.set_detail(detail.into());
                })
            });
        });
        if let Err(error) = spawned {
            log!("cannot save the picture: {error}");
            self.window.set_busy(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(pixels: &Pixels) -> Vec<u8> {
        pixels.as_slice().iter().map(|p| p.r).collect()
    }

    #[test]
    fn pictures_from_grim() {
        let mut bytes = b"P6\n2 1\n255\n".to_vec();
        bytes.extend([10, 1, 2, 32, 4, 5]);
        let pixels = parse_ppm(&bytes).unwrap();
        assert_eq!((pixels.width(), pixels.height()), (2, 1));
        assert_eq!(numbers(&pixels), [10, 32]);
        assert!(parse_ppm(&bytes[..15]).is_none());
        assert!(parse_ppm(b"P6 0 0 255 ").is_none());
        assert!(parse_ppm(b"").is_none());
    }

    #[test]
    fn cutting() {
        // 0 1 2
        // 3 4 5
        let mut from = Pixels::new(3, 2);
        for (i, pixel) in from.make_mut_slice().iter_mut().enumerate() {
            pixel.r = i as u8;
        }
        let part = cut(&from, 1.0, 0.0, 2.0, 2.0).unwrap();
        assert_eq!((part.width(), numbers(&part)), (2, vec![1, 2, 4, 5]));
        // Over the edges.
        assert_eq!(numbers(&cut(&from, -5.0, 1.2, 6.4, 50.0).unwrap()), [3]);
        assert!(cut(&from, 5.0, 0.0, 9.0, 9.0).is_none());
        assert!(cut(&from, 0.0, 0.0, 0.2, 2.0).is_none());
    }

    #[test]
    fn names() {
        let dir = std::env::temp_dir().join(format!("rde-shot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let now =
            time::Local { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5, weekday: 5 };
        let name = free_name(&dir, "Foto", &now);
        assert_eq!(name, "Foto 2026-01-02 03-04-05.png");
        std::fs::write(dir.join(name), "").unwrap();
        assert_eq!(free_name(&dir, "Foto", &now), "Foto 2026-01-02 03-04-05 (2).png");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
