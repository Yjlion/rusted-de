//! Video player. It is a program of its own, because GStreamer would make all the small
//! ones slower to start.

#[path = "../../rde-ui/share/chooser.rs"]
mod chooser;
#[path = "../../rde-ui/share/window.rs"]
mod common;
mod player;
mod screen;

use player::{Event, Kind, Player, Problem};
use rde_common::config::Config;
use rde_common::{apply_theme, sort::natural, xdg};
use slint::{ComponentHandle, Global, Image, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

slint::include_modules!();

const FILMS: [&str; 17] = [
    "mp4", "m4v", "mkv", "webm", "avi", "mov", "mpg", "mpeg", "ogv", "wmv", "asf", "flv", "3gp",
    "ts", "m2ts", "vob", "divx",
];
const SOUNDS: [&str; 10] = ["mp3", "ogg", "oga", "opus", "flac", "wav", "m4a", "aac", "wma", "mka"];
const SPEEDS: [f64; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

struct App {
    window: VideoWindow,
    player: Player,
    /// What was given at the start. Without it the folder of the file counts.
    list: RefCell<Vec<PathBuf>>,
    path: RefCell<Option<PathBuf>>,
    speed: Cell<usize>,
    /// Runs while something plays.
    clock: Timer,
    screen: RefCell<screen::Screen>,
    /// The end has been reached, so "play" means from the start.
    ended: Cell<bool>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

fn main() {
    rde_common::desktop::hide_session_bus();
    if std::env::args().nth(1).is_some_and(|argument| argument == "--version") {
        println!("rde-video {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Err(error) = run() {
        eprintln!("rde-video: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let window = VideoWindow::new()?;
    slint::set_xdg_app_id("rde-video")?;
    let config = Config::load();
    apply_theme!(&window, Theme, &config);
    window.set_menu_bar(config.menu_bar.video);
    let player = Player::new(|era, event| {
        let _ = slint::invoke_from_event_loop(move || {
            with(|app| {
                if app.player.era() == era {
                    app.event(event);
                }
            })
        });
    })?;
    let app = Rc::new(App {
        window,
        player,
        list: RefCell::default(),
        path: RefCell::default(),
        speed: Cell::new(2),
        clock: Timer::default(),
        screen: RefCell::default(),
        ended: Cell::new(false),
    });
    APP.set(Some(app.clone()));
    app.connect();
    app.show_tracks();
    app.player.set_volume(app.window.get_volume().into());
    let files: Vec<PathBuf> =
        std::env::args_os().skip(1).map(|file| common::path_argument(&file)).collect();
    if let Some(first) = files.first().cloned() {
        if files.len() > 1 {
            *app.list.borrow_mut() = files;
        }
        // Once the size of the window is known.
        Timer::single_shot(Duration::ZERO, move || with(|app| app.open(first)));
    }
    common::on_settings(|config| {
        with(|app| {
            apply_theme!(&app.window, Theme, &config);
            app.window.set_menu_bar(config.menu_bar.video);
        })
    });
    let result = app.window.run();
    app.player.close();
    Ok(result?)
}

fn has_extension(path: &Path, known: &[&str]) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    known.iter().any(|known| extension.eq_ignore_ascii_case(known))
}

fn is_playable(path: &Path) -> bool {
    has_extension(path, &FILMS) || has_extension(path, &SOUNDS)
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The other files of this kind in the folder, in the order Files shows them.
fn neighbours(path: &Path) -> Vec<PathBuf> {
    let same: &[&str] = if has_extension(path, &SOUNDS) { &SOUNDS } else { &FILMS };
    let dir = path.parent().unwrap_or(Path::new("/"));
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found: Vec<PathBuf> = entries
        .map(|entry| entry.path())
        .filter(|p| p == path || has_extension(p, same) && !file_name(p).starts_with('.'))
        .collect();
    found.sort_by(|a, b| natural(&file_name(a), &file_name(b)));
    found
}

/// `1:02:03`, or `2:03` when no hours are needed.
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_open(|| with(App::choose));
        window.on_quit(|| with(|app| common::close(&app.window)));
        window.on_menu_bar_switched(|shown| common::save_settings(|c| c.menu_bar.video = shown));
        window.on_toggle(|| with(App::toggle));
        window.on_step(|by| with(|app| app.step(by as isize)));
        window.on_skip(|seconds| with(|app| app.skip(seconds)));
        window.on_jump(|part| {
            with(|app| {
                app.ended.set(false);
                if let Some(length) = app.player.duration() {
                    app.player.jump(length.mul_f32(part.clamp(0.0, 1.0)), false);
                }
            })
        });
        window.on_volume_changed(|| {
            with(|app| {
                let volume = if app.window.get_muted() { 0.0 } else { app.window.get_volume() };
                app.player.set_volume(volume.into());
            })
        });
        window.on_change_speed(|by| {
            with(|app| {
                let speed = if by == 0 { 2 } else { app.speed.get() as i32 + by };
                app.speed.set(speed.clamp(0, SPEEDS.len() as i32 - 1) as usize);
                app.window.set_speed(SPEEDS[app.speed.get()] as f32);
                app.player.set_speed(SPEEDS[app.speed.get()]);
            })
        });
        window.on_resized(|width, height| with(|app| app.player.fit(width, height)));
        window.on_pick_track(|sound, id| {
            with(|app| {
                let kind = if sound { Kind::Sound } else { Kind::Text };
                app.player.choose(kind, Some(id.as_str()).filter(|id| !id.is_empty()));
                app.show_tracks();
            })
        });
        window.on_toggle_full(|| {
            with(|app| {
                let full = !app.window.get_full();
                app.window.set_full(full);
                app.window.window().set_fullscreen(full);
            })
        });
    }

    fn choose(&self) {
        let path = self.path.borrow();
        let dir = path.as_deref().and_then(Path::parent);
        let dir = dir.map_or_else(|| xdg::user_dir("VIDEOS"), Path::to_path_buf);
        let chooser = Global::<VideoWindow>::as_weak(&self.window.global::<Chooser>());
        chooser::open(chooser, &dir, None, is_playable, |path| {
            with(|app| {
                app.list.borrow_mut().clear();
                app.open(path);
            })
        });
    }

    fn open(&self, path: PathBuf) {
        let window = &self.window;
        window.set_name(file_name(&path).into());
        window.set_artist("".into());
        window.set_note(VideoNote::None);
        window.set_has_picture(false);
        window.set_picture(Image::default());
        window.set_several(self.files(&path).len() > 1);
        window.set_elapsed("0:00".into());
        window.set_length("".into());
        window.set_place(0.0);
        window.set_speed(1.0);
        window.set_opened(true);
        self.speed.set(2);
        self.ended.set(false);
        if !self.player.open(&path) {
            self.fail(VideoNote::Missing);
        }
        *self.path.borrow_mut() = Some(path);
        self.show_tracks();
    }

    fn files(&self, path: &Path) -> Vec<PathBuf> {
        let list = self.list.borrow();
        // Read again each time: files come and go.
        if list.is_empty() { neighbours(path) } else { list.clone() }
    }

    /// The file after or before this one, if there is one.
    fn next(&self, by: isize) -> Option<PathBuf> {
        let path = self.path.borrow().clone()?;
        let all = self.files(&path);
        let index = all.iter().position(|p| *p == path)?;
        all.get(index.checked_add_signed(by)?).cloned()
    }

    fn step(&self, by: isize) {
        // Back means from the start, unless this is the start.
        if by < 0 && self.player.position().is_some_and(|p| p > Duration::from_secs(5)) {
            return self.player.jump(Duration::ZERO, true);
        }
        if let Some(path) = self.next(by) {
            self.open(path);
        }
    }

    fn toggle(&self) {
        if self.path.borrow().is_none() {
            return self.choose();
        }
        if self.ended.replace(false) {
            self.player.jump(Duration::ZERO, true);
        }
        self.player.play(!self.window.get_playing());
    }

    fn skip(&self, seconds: i32) {
        let Some(now) = self.player.position() else { return };
        let by = Duration::from_secs(seconds.unsigned_abs().into());
        let mut to = if seconds < 0 { now.saturating_sub(by) } else { now + by };
        if let Some(length) = self.player.duration() {
            to = to.min(length);
        }
        self.ended.set(false);
        self.player.jump(to, true);
    }

    fn event(&self, event: Event) {
        match event {
            Event::Frame => {
                if let Some(frame) = self.player.take() {
                    self.window.set_picture(Image::from_rgb8(frame));
                    self.window.set_has_picture(true);
                }
            }
            Event::Playing(playing) => self.playing(playing),
            Event::Arrived => {
                self.player.arrived();
                self.tick();
            }
            Event::Selected(tracks) => {
                self.player.selected(tracks);
                self.show_tracks();
            }
            Event::End => self.end(),
            Event::Tracks(tracks) => {
                self.player.set_tracks(tracks);
                self.show_tracks();
            }
            Event::Title(title, artist) => {
                if let Some(title) = title {
                    self.window.set_name(title.into());
                }
                if let Some(artist) = artist {
                    self.window.set_artist(artist.into());
                }
            }
            Event::NoSound => self.player.restart(),
            Event::Problem(Problem::Codec(name)) => {
                if !name.is_empty() {
                    self.window.set_codec(name.into());
                }
                // Sound may still go on without the picture, or the other way round.
                self.window.set_note(VideoNote::Codec);
            }
            // The better explanation came first.
            Event::Problem(_) if self.window.get_note() == VideoNote::Codec => {
                self.fail(VideoNote::Codec);
            }
            Event::Problem(problem) => self.fail(match problem {
                Problem::Missing => VideoNote::Missing,
                Problem::Unreadable => VideoNote::Unreadable,
                _ => VideoNote::Failed,
            }),
        }
    }

    fn playing(&self, playing: bool) {
        self.window.set_playing(playing);
        self.screen.borrow_mut().keep_on(playing && self.window.get_has_picture());
        if playing {
            self.player.ready();
            self.clock.start(TimerMode::Repeated, Duration::from_millis(500), || with(App::tick));
        } else {
            self.clock.stop();
        }
        self.tick();
    }

    fn fail(&self, note: VideoNote) {
        self.player.close();
        self.playing(false);
        self.window.set_note(note);
    }

    fn end(&self) {
        let path = self.path.borrow().clone();
        // Songs of a folder follow each other, films only if somebody has put them together.
        let go_on = !self.list.borrow().is_empty()
            || path.is_some_and(|path| has_extension(&path, &SOUNDS));
        match self.next(1).filter(|_| go_on) {
            Some(next) => self.open(next),
            None => {
                self.player.play(false);
                self.ended.set(true);
                self.playing(false);
            }
        }
    }

    fn tick(&self) {
        let (Some(position), Some(length)) = (self.player.position(), self.player.duration())
        else {
            return;
        };
        let window = &self.window;
        window.set_elapsed(clock(position).into());
        window.set_length(clock(length).into());
        if !window.get_dragging() && !length.is_zero() {
            window.set_place(position.as_secs_f32() / length.as_secs_f32());
        }
        // The first picture comes a little later than the sound.
        self.screen.borrow_mut().keep_on(window.get_playing() && window.get_has_picture());
    }

    fn show_tracks(&self) {
        let entries = |kind: Kind| {
            self.player
                .tracks(kind)
                .into_iter()
                .enumerate()
                .map(|(i, (track, chosen))| MenuEntry {
                    id: track.id.into(),
                    text: match track.name.as_str() {
                        "" => self.window.invoke_track_name(i as i32 + 1),
                        name => name.into(),
                    },
                    checked: chosen,
                    ..Default::default()
                })
                .collect::<Vec<_>>()
        };
        let texts = entries(Kind::Text);
        let none = MenuEntry {
            text: self.window.invoke_no_text(),
            checked: !texts.iter().any(|entry| entry.checked),
            ..Default::default()
        };
        let mut sounds = entries(Kind::Sound);
        if sounds.is_empty() {
            sounds.push(MenuEntry { off: true, ..none.clone() });
        }
        self.window.set_sounds(common::model(sounds));
        self.window.set_texts(common::model(std::iter::once(none).chain(texts)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(clock(Duration::from_secs(5)), "0:05");
        assert_eq!(clock(Duration::from_secs(754)), "12:34");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn kinds_of_files() {
        assert!(is_playable(Path::new("/a/Film.MKV")));
        assert!(is_playable(Path::new("song.mp3")));
        assert!(!is_playable(Path::new("mp3")));
        assert!(!is_playable(Path::new("notes.txt")));
    }
}
