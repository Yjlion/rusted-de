use crate::apps::{self, TaskIcons};
use crate::inhibit;
use crate::login1;
use crate::notify::{self, Notification, Request};
use crate::system::{self, Volume};
use rde_common::config::{self, Config, Edge};
use rde_common::desktop::{self, App};
use rde_common::{apply_theme, battery, labwc, locale, log, look, proxy, time};
use rde_layer::{
    Anchor, Background, DesktopPress, KeyboardInteractivity, Layer, LayerOptions, Solid, Toplevel,
    ToplevelAction,
};
use slint::{ComponentHandle, Image, ModelRc, SharedPixelBuffer, SharedString, Timer, VecModel};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use zbus::blocking::Connection;

mod connect;

slint::include_modules!();

const HISTORY: usize = 50;
const MAX_TOASTS: usize = 4;
/// evdev code of the mouse button.
const RIGHT: u32 = 0x111;
/// The server counts upwards from one.
const BATTERY_NOTE: u32 = i32::MAX as u32;

/// Whatever is currently popped up, and the invisible surface behind it that
/// catches clicks elsewhere.
struct Popup {
    kind: &'static str,
    hide: Box<dyn Fn()>,
    _catcher: Option<Solid>,
}

struct Entry {
    note: Notification,
    time: String,
    image: Option<Image>,
}

/// Colour and picture behind the windows.
type Wanted = (String, Option<PathBuf>);

struct Panel {
    config: RefCell<Config>,
    bar: RefCell<Option<Bar>>,
    /// What the background shows, and the surfaces that do.
    wallpaper: RefCell<Option<(Wanted, Background)>>,
    popup: RefCell<Option<Popup>>,
    favorites: RefCell<Vec<App>>,
    windows: RefCell<Vec<Toplevel>>,
    /// Names of the screens that are on.
    outputs: RefCell<Vec<String>>,
    task_icons: RefCell<TaskIcons>,
    /// Index into the configured keyboard layouts.
    layout: Cell<usize>,
    bus: Connection,
    toasts: RefCell<Option<Toasts>>,
    shown: RefCell<Vec<Entry>>,
    history: RefCell<Vec<Entry>>,
    unread: Cell<usize>,
    /// The last level of the battery there was a warning about.
    warned: Cell<Option<i32>>,
    osd_timer: Timer,
    network: connect::Network,
    bluetooth: connect::Bluetooth,
    /// A program shows something that nobody touches the computer for.
    keep_on: Cell<bool>,
}

thread_local! {
    static PANEL: RefCell<Option<Rc<Panel>>> = const { RefCell::new(None) };
}

fn panel() -> Option<Rc<Panel>> {
    PANEL.with_borrow(|p| p.clone())
}

fn on_ui_thread(action: impl FnOnce(Rc<Panel>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(panel) = panel() {
            action(panel);
        }
    });
}

/// Runs after the current callback, when it is safe to destroy its component.
fn later(action: impl FnOnce(Rc<Panel>) + 'static) {
    Timer::single_shot(Duration::ZERO, move || {
        if let Some(panel) = panel() {
            action(panel);
        }
    });
}

pub fn run() -> Result<(), Box<dyn Error>> {
    // The name on the bus doubles as the single-instance check.
    let bus = notify::serve(|request| on_ui_thread(|panel| panel.request(request)))?;
    rde_layer::init()?;
    let panel = Rc::new(Panel {
        config: RefCell::new(Config::load()),
        bar: RefCell::default(),
        wallpaper: RefCell::default(),
        popup: RefCell::default(),
        favorites: RefCell::default(),
        windows: RefCell::default(),
        outputs: RefCell::default(),
        task_icons: RefCell::default(),
        layout: Cell::new(0),
        bus,
        toasts: RefCell::default(),
        shown: RefCell::default(),
        history: RefCell::default(),
        unread: Cell::new(0),
        warned: Cell::new(None),
        osd_timer: Timer::default(),
        network: connect::Network::default(),
        bluetooth: connect::Bluetooth::default(),
        keep_on: Cell::new(false),
    });
    PANEL.set(Some(panel.clone()));
    inhibit::serve(&panel.bus, |keep_on| {
        on_ui_thread(move |panel| {
            panel.keep_on.set(keep_on);
            panel.watch_idle();
            if keep_on {
                // They may be off already, and nobody would tell us to switch them on.
                rde_layer::power_screens(true);
            }
        })
    });
    look::apply(&panel.config.borrow());
    // Inherited ones may be others than the last time; without any there is nothing to tell.
    if proxy::inherited().iter().any(|value| !value.is_empty()) {
        proxy::tell(&panel.config.borrow().proxy);
    }
    panel.build()?;
    rde_layer::on_toplevels(|windows| {
        if let Some(panel) = self::panel() {
            panel.set_windows(windows);
        }
    });
    if let Some(dir) = Config::path().parent() {
        config::watch(dir.into(), "config.toml", || on_ui_thread(|panel| panel.reload()));
    }
    time::every_minute(|| on_ui_thread(|panel| panel.tick()));
    // Ticking looks at the time zone again.
    config::watch("/etc".into(), "localtime", || on_ui_thread(|panel| panel.tick()));
    panel.config.borrow().display.outputs.iter().for_each(|line| system::arrange_screen(line));
    *panel.outputs.borrow_mut() = rde_layer::outputs();
    rde_layer::on_outputs(|names| {
        if let Some(panel) = self::panel() {
            let before = panel.outputs.replace(names.clone());
            let saved = &panel.config.borrow().display.outputs;
            let new = system::arrivals(saved, &before, &names);
            new.into_iter().for_each(system::arrange_screen);
        }
    });
    // In case the last panel ended while they were off.
    rde_layer::power_screens(true);
    panel.watch_idle();
    rde_layer::on_desktop_press(|press| {
        if let Some(panel) = self::panel() {
            panel.close_popup();
            if press.button == RIGHT || press.touch {
                panel.open_desktop_menu(&press);
            }
        }
    });
    login1::watch_sleep();
    slint::run_event_loop_until_quit()?;
    Ok(())
}

fn picture(note: &Notification) -> Option<Image> {
    if let Some(p) = &note.picture {
        let buffer = SharedPixelBuffer::clone_from_slice(&p.rgba, p.width, p.height);
        return Some(Image::from_rgba8(buffer));
    }
    apps::load_icon(note.icon.strip_prefix("file://").unwrap_or(&note.icon))
}

fn note_model(entries: &[Entry]) -> ModelRc<Note> {
    let notes: Vec<Note> = entries
        .iter()
        .map(|entry| Note {
            id: entry.note.id as i32,
            app: entry.note.app.as_str().into(),
            summary: entry.note.summary.as_str().into(),
            body: entry.note.body.as_str().into(),
            time: entry.time.as_str().into(),
            icon: entry.image.clone().unwrap_or_default(),
            has_icon: entry.image.is_some(),
            critical: entry.note.critical,
            actions: ModelRc::from(
                entry
                    .note
                    .actions
                    .iter()
                    .map(|a| SharedString::from(&a.1))
                    .collect::<Vec<_>>()
                    .as_slice(),
            ),
        })
        .collect();
    ModelRc::new(VecModel::from(notes))
}

fn launcher(app: &App) -> Launcher {
    let icon = apps::load_icon(&app.icon);
    Launcher {
        name: app.name.as_str().into(),
        comment: app.comment.as_str().into(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
    }
}

impl Panel {
    /// (Re)creates the bar and the background.
    fn build(self: &Rc<Self>) -> Result<(), Box<dyn Error>> {
        let config = self.config.borrow().clone();
        let edge = match config.panel.position {
            Edge::Top => Anchor::TOP,
            Edge::Bottom => Anchor::BOTTOM,
        };
        let options = LayerOptions {
            namespace: "rde-panel",
            anchor: edge | Anchor::LEFT | Anchor::RIGHT,
            size: (0, config.panel.height),
            exclusive_zone: config.panel.height as i32,
            ..Default::default()
        };
        let bar = rde_layer::create(options, Bar::new)?;
        apply_theme!(&bar, Theme, &config);
        bar.set_on_top(config.panel.position == Edge::Top);

        bar.on_menu(|| later(|p| p.toggle_menu()));
        bar.on_calendar(|| later(|p| p.toggle_calendar()));
        bar.on_volume(|x| later(move |p| p.toggle_volume(x)));
        bar.on_task_menu(|id, x| later(move |p| p.open_task_menu(id, x)));
        bar.on_volume_step(|step| later(move |p| p.step_volume(step > 0)));
        bar.on_next_layout(|| later(|p| p.next_layout()));
        bar.set_keyboard(config.panel.keyboard_button);
        bar.on_toggle_keyboard(|| {
            if let Err(error) = desktop::spawn(&["rde-keyboard"]) {
                log!("rde-keyboard: {error}");
            }
        });
        bar.on_network(|x| later(move |p| p.toggle_network(x)));
        bar.on_bluetooth(|x| later(move |p| p.toggle_bluetooth(x)));
        bar.on_launch(|index| {
            if let Some(panel) = panel()
                && let Some(app) = panel.favorites.borrow().get(index as usize)
            {
                panel.launch(app);
            }
        });
        bar.on_activate(|id| {
            let Some(panel) = panel() else { return };
            let active = panel.windows.borrow().iter().any(|w| w.id == id as u32 && w.active);
            rde_layer::toplevel_action(
                id as u32,
                if active { ToplevelAction::Minimize } else { ToplevelAction::Activate },
            );
        });

        let language = locale::current(&config);
        let mut all = desktop::all(language);
        let favorites: Vec<App> = config
            .panel
            .favorites
            .iter()
            .filter_map(|id| Some(all.remove(all.iter().position(|app| &app.id == id)?)))
            .collect();
        bar.set_favorites(ModelRc::new(VecModel::from(
            favorites.iter().map(launcher).collect::<Vec<_>>(),
        )));
        *self.favorites.borrow_mut() = favorites;
        bar.show()?;
        if let Some(old) = self.bar.borrow_mut().replace(bar) {
            let _ = old.hide();
        }

        self.set_wallpaper(&config);
        self.show_windows();
        self.show_layout();
        self.show_bell();
        self.tick();
        let volume = system::volume();
        self.show_volume(volume);
        self.show_connection();
        self.show_bluetooth();
        Ok(())
    }

    fn set_wallpaper(&self, config: &Config) {
        let look = &config.appearance;
        let wanted = (look.background.clone(), look.wallpaper.clone());
        if self.wallpaper.borrow().as_ref().is_some_and(|(shown, _)| *shown == wanted) {
            return;
        }
        let color = config::parse_color(&look.background).unwrap_or([47, 69, 80]);
        let paint = look.wallpaper.clone().map(|path| {
            move |width, height| match rde_picture::fill(&path, width, height) {
                Ok(bytes) => Some((width, height, bytes)),
                Err(problem) => {
                    log!("no picture on the background, {}: {problem:?}", path.display());
                    None
                }
            }
        });
        // The old one goes last, so that nothing else shines through.
        let new = rde_layer::background(color, paint);
        *self.wallpaper.borrow_mut() = Some((wanted, new));
    }

    fn reload(self: &Rc<Self>) {
        let new = Config::load();
        let old = self.config.replace(new.clone());
        if new == old {
            return;
        }
        if new.input.layouts != old.input.layouts {
            self.layout.set(0);
        }
        if new.power != old.power {
            self.watch_idle();
        }
        // Window colours, keyboard and mouse are the compositor's business.
        if let Err(error) = labwc::apply(&new, self.layout.get()) {
            log!("cannot reload the compositor: {error}");
        }
        look::apply(&new);
        if new.proxy != old.proxy {
            proxy::tell(&new.proxy);
        }
        self.close_popup();
        if let Err(error) = self.build() {
            log!("cannot rebuild the panel: {error}");
        }
    }

    /// Switches the screens off when nobody is there. The compositor watches for that.
    fn watch_idle(&self) {
        let minutes = match self.keep_on.get() {
            true => 0,
            false => self.config.borrow().power.screen_off,
        };
        rde_layer::on_idle(Duration::from_secs(u64::from(minutes) * 60), |idle| {
            let Some(panel) = panel() else { return };
            if idle && panel.config.borrow().power.lock && system::can_lock() {
                system::power("lock");
            }
            rde_layer::power_screens(!idle);
        });
    }

    fn with_bar(&self, action: impl FnOnce(&Bar)) {
        if let Some(bar) = &*self.bar.borrow() {
            action(bar);
        }
    }

    /// Updates clock and battery.
    fn tick(&self) {
        time::follow_zone();
        let now = time::now();
        let battery = battery::battery();
        self.with_bar(|bar| {
            bar.set_clock(now.clock(self.config.borrow().panel.clock_24h).into());
            bar.set_battery(battery.map_or(-1, |b| b.percent));
            bar.set_charging(battery.is_some_and(|b| b.charging));
        });
        if let Some(battery) = battery {
            self.warn_about(battery);
        }
    }

    fn warn_about(&self, battery: battery::Battery) {
        let mut warned = self.warned.get();
        if battery::warning(battery, &mut warned).is_some() {
            let texts = self.bar.borrow().as_ref().map(|bar| {
                (bar.get_battery_low().to_string(), bar.get_battery_advice().to_string())
            });
            let (summary, body) = texts.unwrap_or_default();
            let icon = "battery".into();
            // Stays until somebody has seen it.
            let note = Notification {
                id: BATTERY_NOTE,
                summary,
                body,
                icon,
                critical: true,
                transient: true,
                ..Default::default()
            };
            self.notify(note);
        } else if battery.charging && self.warned.get().is_some() {
            self.close_note(BATTERY_NOTE, notify::EXPIRED);
        }
        self.warned.set(warned);
    }

    fn launch(&self, app: &App) {
        if let Err(error) = desktop::launch(app, &[]) {
            log!("cannot start {}: {error}", app.id);
        }
    }

    fn open_settings(&self, page: &str) {
        self.close_popup();
        if let Err(error) = desktop::spawn(&["rde-settings", page]) {
            log!("rde-settings: {error}");
        }
    }

    // Window list

    fn set_windows(&self, windows: Vec<Toplevel>) {
        self.task_icons.borrow_mut().retain(|id| windows.iter().any(|w| w.app_id == id));
        *self.windows.borrow_mut() = windows;
        self.show_windows();
    }

    fn show_windows(&self) {
        let language = locale::current(&self.config.borrow());
        let mut icons = self.task_icons.borrow_mut();
        let tasks: Vec<Task> = self
            .windows
            .borrow()
            .iter()
            .map(|window| {
                let icon = icons.get(&window.app_id, || desktop::all(language));
                let title = if window.title.is_empty() { &window.app_id } else { &window.title };
                Task {
                    id: window.id as i32,
                    title: title.as_str().into(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    active: window.active,
                    minimized: window.minimized,
                }
            })
            .collect();
        self.with_bar(|bar| bar.set_tasks(ModelRc::new(VecModel::from(tasks))));
    }

    // Keyboard layout

    fn next_layout(&self) {
        let config = self.config.borrow();
        let count = config.input.layouts.len();
        if count < 2 {
            return;
        }
        self.layout.set((self.layout.get() + 1) % count);
        if let Err(error) = labwc::apply(&config, self.layout.get()) {
            log!("cannot switch the keyboard layout: {error}");
        }
        drop(config);
        self.show_layout();
    }

    fn show_layout(&self) {
        let config = self.config.borrow();
        let name = labwc::layout_label(&config, self.layout.get());
        self.with_bar(|bar| bar.set_layout(name.into()));
    }

    // Popups

    fn close_popup(&self) {
        self.network.closed();
        self.bluetooth.closed();
        if let Some(popup) = self.popup.take() {
            (popup.hide)();
        }
    }

    /// Closes any open popup. Returns whether it was one of this kind.
    fn close_if(&self, kind: &str) -> bool {
        let same = self.popup.borrow().as_ref().is_some_and(|p| p.kind == kind);
        self.close_popup();
        same
    }

    /// Popup placement next to the bar; `x` centres it below a point of the bar.
    fn popup_options(&self, at_start: bool, x: Option<f32>, width: u32) -> LayerOptions {
        let config = self.config.borrow();
        let rtl = locale::current(&config).rtl;
        let edge = match config.panel.position {
            Edge::Top => Anchor::TOP,
            Edge::Bottom => Anchor::BOTTOM,
        };
        let mut left = 0;
        let side = match x {
            Some(x) => {
                let bar = self.bar.borrow().as_ref().map_or(0, |b| {
                    let window = b.window();
                    (window.size().width as f32 / window.scale_factor()) as i32
                });
                left = (x as i32 - width as i32 / 2).clamp(0, (bar - width as i32).max(0));
                Anchor::LEFT
            }
            None if at_start != rtl => Anchor::LEFT,
            None => Anchor::RIGHT,
        };
        LayerOptions {
            namespace: "rde-popup",
            layer: Layer::Overlay,
            anchor: edge | side,
            fit_content: true,
            margin: (4, 4, 4, left.max(4)),
            keyboard: KeyboardInteractivity::Exclusive,
            ..Default::default()
        }
    }

    fn open<C: ComponentHandle + 'static>(&self, kind: &'static str, component: C) {
        // The volume shown for a moment must not swallow clicks and wheel turns.
        let passive = kind == "osd";
        let catcher = (!passive)
            .then(|| {
                rde_layer::solid(
                    LayerOptions {
                        namespace: "rde-catcher",
                        layer: Layer::Top,
                        anchor: Anchor::all(),
                        exclusive_zone: -1,
                        ..Default::default()
                    },
                    [0, 0, 0, 0],
                    |_| later(|p| p.close_popup()),
                )
            })
            .flatten();
        if let Err(error) = component.show() {
            log!("cannot open {kind}: {error}");
            return;
        }
        let hide = Box::new(move || {
            let _ = component.hide();
        });
        *self.popup.borrow_mut() = Some(Popup { kind, hide, _catcher: catcher });
    }

    fn toggle_menu(self: &Rc<Self>) {
        if self.close_if("menu") {
            return;
        }
        let config = self.config.borrow().clone();
        let font = config.appearance.font_size;
        let mut options = self.popup_options(true, None, 0);
        options.fit_content = false;
        options.size = (font * 40, font * 38);
        let menu = match rde_layer::create(options, MenuPopup::new) {
            Ok(menu) => menu,
            Err(error) => return log!("menu: {error}"),
        };
        apply_theme!(&menu, Theme, &config);
        menu.set_user(std::env::var("USER").unwrap_or_default().into());

        let all: Rc<Vec<App>> = Rc::new(
            desktop::all(locale::current(&config)).into_iter().filter(|a| !a.hidden).collect(),
        );
        // Icons are loaded once per opened menu, not once per search.
        let launchers: Rc<Vec<Launcher>> = Rc::new(all.iter().map(launcher).collect());
        let visible: Rc<RefCell<Vec<usize>>> = Rc::default();
        let show = {
            let (weak, visible, launchers) = (menu.as_weak(), visible.clone(), launchers);
            move |indices: Vec<usize>| {
                let Some(menu) = weak.upgrade() else { return };
                let rows: Vec<_> = indices.iter().map(|&i| launchers[i].clone()).collect();
                menu.set_apps(ModelRc::new(VecModel::from(rows)));
                menu.set_current(0);
                *visible.borrow_mut() = indices;
            }
        };
        show((0..all.len()).collect());
        menu.on_search({
            let (all, show, weak) = (all.clone(), show.clone(), menu.as_weak());
            move |text| {
                weak.unwrap().set_category(0);
                show(apps::search(&all, &text));
            }
        });
        menu.on_pick_category({
            let (all, weak) = (all.clone(), menu.as_weak());
            move |category| {
                weak.unwrap().set_category(category);
                show(
                    (0..all.len())
                        .filter(|&i| apps::in_category(&all[i], category as usize))
                        .collect(),
                );
            }
        });
        menu.on_launch(move |index| {
            if let Some(&index) = visible.borrow().get(index as usize)
                && let Some(panel) = panel()
            {
                panel.launch(&all[index]);
                later(|p| p.close_popup());
            }
        });
        menu.on_settings(|| later(|p| p.open_settings("")));
        menu.set_can_lock(system::can_lock());
        menu.on_power(|action| {
            system::power(&action);
            later(|p| p.close_popup());
        });
        menu.on_dismissed(|| later(|p| p.close_popup()));
        self.open("menu", menu);
    }

    fn open_task_menu(&self, id: i32, x: f32) {
        self.close_popup();
        let Some(window) = self.windows.borrow().iter().find(|w| w.id == id as u32).cloned() else {
            return;
        };
        let config = self.config.borrow().clone();
        let width = config.appearance.font_size * 13;
        let menu = match rde_layer::create(self.popup_options(true, Some(x), width), TaskMenu::new)
        {
            Ok(menu) => menu,
            Err(error) => return log!("window menu: {error}"),
        };
        apply_theme!(&menu, Theme, &config);
        menu.set_is_minimized(window.minimized);
        menu.set_is_maximized(window.maximized);
        menu.on_pick(move |action| {
            let action = match action.as_str() {
                "activate" => ToplevelAction::Activate,
                "minimize" => ToplevelAction::Minimize,
                "maximize" => ToplevelAction::ToggleMaximize,
                _ => ToplevelAction::Close,
            };
            rde_layer::toplevel_action(id as u32, action);
            later(|p| p.close_popup());
        });
        menu.on_dismissed(|| later(|p| p.close_popup()));
        self.open("task", menu);
    }

    /// Opens towards the middle of the screen, so that it always fits.
    fn open_desktop_menu(&self, press: &DesktopPress) {
        let config = self.config.borrow().clone();
        let ((x, y), (width, height)) = (press.position, press.screen_size);
        let (from_left, from_top) = (x < width / 2.0, y < height / 2.0);
        let horizontal = if from_left { Anchor::LEFT } else { Anchor::RIGHT };
        let vertical = if from_top { Anchor::TOP } else { Anchor::BOTTOM };
        let (right, bottom) = ((width - x) as i32, (height - y) as i32);
        let options = LayerOptions {
            namespace: "rde-popup",
            layer: Layer::Overlay,
            anchor: horizontal | vertical,
            fit_content: true,
            exclusive_zone: -1,
            margin: (y as i32, right, bottom, x as i32),
            keyboard: KeyboardInteractivity::Exclusive,
            screen: Some(press.screen.clone()),
            ..Default::default()
        };
        let menu = match rde_layer::create(options, DesktopMenu::new) {
            Ok(menu) => menu,
            Err(error) => return log!("desktop menu: {error}"),
        };
        apply_theme!(&menu, Theme, &config);
        menu.set_can_lock(system::can_lock());
        menu.set_can_magnify(desktop::in_path("rde-magnifier"));
        menu.on_pick(|action| {
            later(move |panel| {
                panel.close_popup();
                let command: &[&str] = match action.as_str() {
                    "files" => &["rde-files"],
                    "terminal" => &["rde-terminal"],
                    "wallpaper" => &["rde-settings", "appearance"],
                    "display" => &["rde-settings", "display"],
                    "magnifier" => &["rde-magnifier"],
                    "lock" => return system::power("lock"),
                    _ => &["rde-settings"],
                };
                if let Err(error) = desktop::spawn(command) {
                    log!("{}: {error}", command[0]);
                }
            })
        });
        menu.on_dismissed(|| later(|p| p.close_popup()));
        self.open("desktop", menu);
    }

    fn toggle_calendar(&self) {
        if self.close_if("calendar") {
            return;
        }
        let config = self.config.borrow().clone();
        let popup = match rde_layer::create(self.popup_options(false, None, 0), CalendarPopup::new)
        {
            Ok(popup) => popup,
            Err(error) => return log!("calendar: {error}"),
        };
        apply_theme!(&popup, Theme, &config);
        let now = time::now();
        popup.set_clock(now.clock(config.panel.clock_24h).into());
        popup.set_year(now.year);
        popup.set_month(now.month as i32);
        popup.set_day(now.day as i32);
        popup.set_weekday(now.weekday as i32);
        // Weeks start on Sunday where these languages are mostly used.
        let sunday = matches!(locale::current(&config).code, "en" | "he" | "yi" | "ja" | "pt_BR");
        popup.set_first_weekday(if sunday { 0 } else { 1 });
        popup.set_do_not_disturb(config.panel.do_not_disturb);
        popup.set_history(note_model(&self.history.borrow()));
        self.unread.set(0);
        self.show_bell();

        let show_month = {
            let weak = popup.as_weak();
            move |year: i32, month: u32| {
                let popup = weak.unwrap();
                popup.set_shown_year(year);
                popup.set_shown_month(month as i32);
                let start = popup.get_first_weekday() as u32;
                popup.set_days(ModelRc::new(VecModel::from(month_days(year, month, start, &now))));
            }
        };
        show_month(now.year, now.month);
        popup.on_step({
            let weak = popup.as_weak();
            move |delta| {
                let popup = weak.unwrap();
                let month = popup.get_shown_year() * 12 + popup.get_shown_month() - 1 + delta;
                show_month(month.div_euclid(12), month.rem_euclid(12) as u32 + 1);
            }
        });
        let weak = popup.as_weak();
        popup.on_clear(move || {
            if let Some(panel) = panel() {
                panel.history.borrow_mut().clear();
                weak.unwrap().set_history(ModelRc::default());
            }
        });
        let weak = popup.as_weak();
        popup.on_remove(move |id| {
            let weak = weak.clone();
            later(move |panel| {
                panel.history.borrow_mut().retain(|e| e.note.id != id as u32);
                if let Some(popup) = weak.upgrade() {
                    popup.set_history(note_model(&panel.history.borrow()));
                }
            });
        });
        popup.on_set_do_not_disturb(|on| {
            later(move |panel| {
                // Adopt the change first, so the file watcher sees nothing new.
                panel.config.borrow_mut().panel.do_not_disturb = on;
                if let Err(error) = Config::update(|c| c.panel.do_not_disturb = on) {
                    log!("cannot save the configuration: {error}");
                }
                panel.show_bell();
            });
        });
        popup.on_dismissed(|| later(|p| p.close_popup()));
        self.open("calendar", popup);
    }

    // Volume

    fn show_volume(&self, volume: Option<Volume>) {
        self.with_bar(|bar| bar.set_muted(volume.is_none_or(|v| v.muted || v.level == 0.0)));
    }

    fn volume_popup(&self, x: Option<f32>, keyboard: bool) -> Option<VolumePopup> {
        let config = self.config.borrow().clone();
        let mut options = self.popup_options(false, x, config.appearance.font_size * 25);
        if !keyboard {
            options.keyboard = KeyboardInteractivity::None;
        }
        let popup = rde_layer::create(options, VolumePopup::new)
            .map_err(|error| log!("volume: {error}"))
            .ok()?;
        apply_theme!(&popup, Theme, &config);
        let volume = system::volume();
        self.show_volume(volume);
        popup.set_available(volume.is_some());
        if let Some(volume) = volume {
            popup.set_volume(volume.level);
            popup.set_muted(volume.muted);
        }
        popup.on_set_volume(system::slide_volume);
        let weak = popup.as_weak();
        popup.on_toggle_mute(move || {
            system::toggle_mute();
            let volume = system::volume();
            weak.unwrap().set_muted(volume.is_some_and(|v| v.muted));
            if let Some(panel) = panel() {
                panel.show_volume(volume);
            }
        });
        popup.on_settings(|| later(|p| p.open_settings("sound")));
        popup.on_dismissed(|| later(|p| p.close_popup()));
        Some(popup)
    }

    fn toggle_volume(&self, x: f32) {
        self.osd_timer.stop();
        if !self.close_if("volume")
            && let Some(popup) = self.volume_popup(Some(x), true)
        {
            self.open("volume", popup);
        }
    }

    fn step_volume(&self, up: bool) {
        system::set_volume(if up { "5%+" } else { "5%-" });
        self.flash_volume();
    }

    /// Short feedback for the volume keys and the mouse wheel.
    fn flash_volume(&self) {
        self.close_popup();
        if let Some(popup) = self.volume_popup(None, false) {
            self.flash(popup);
        }
    }

    fn flash<C: ComponentHandle + 'static>(&self, popup: C) {
        self.open("osd", popup);
        self.osd_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(1500), || {
            later(|p| p.close_popup())
        });
    }

    fn step_brightness(&self, up: bool) {
        let Some(level) = login1::step_brightness(up) else { return };
        self.close_popup();
        let config = self.config.borrow().clone();
        let options = LayerOptions {
            keyboard: KeyboardInteractivity::None,
            ..self.popup_options(false, None, config.appearance.font_size * 21)
        };
        match rde_layer::create(options, BrightnessPopup::new) {
            Ok(popup) => {
                apply_theme!(&popup, Theme, &config);
                popup.set_level(level);
                self.flash(popup);
            }
            Err(error) => log!("brightness: {error}"),
        }
    }

    // Notifications and commands

    fn request(self: &Rc<Self>, request: Request) {
        match request {
            Request::Notify(note) => self.notify(note),
            Request::Close(id) => self.close_note(id, notify::CLOSED_BY_CALL),
            Request::Command(command) => match command.as_str() {
                "menu" => self.toggle_menu(),
                "calendar" => self.toggle_calendar(),
                "next-layout" => self.next_layout(),
                "volume-up" | "volume-down" => {
                    self.step_volume(command == "volume-up");
                }
                "volume-mute" => {
                    system::toggle_mute();
                    self.flash_volume();
                }
                "brightness-up" | "brightness-down" => {
                    self.step_brightness(command == "brightness-up");
                }
                "quit" => {
                    let _ = slint::quit_event_loop();
                }
                other => log!("unknown command {other}"),
            },
        }
    }

    fn notify(&self, note: Notification) {
        let entry = || Entry {
            time: time::now().clock(self.config.borrow().panel.clock_24h),
            image: picture(&note),
            note: note.clone(),
        };
        if !note.transient {
            let mut history = self.history.borrow_mut();
            history.retain(|e| e.note.id != note.id);
            history.insert(0, entry());
            history.truncate(HISTORY);
            self.unread.set(self.unread.get() + 1);
        }
        if note.critical || !self.config.borrow().panel.do_not_disturb {
            let mut shown = self.shown.borrow_mut();
            match shown.iter_mut().find(|e| e.note.id == note.id) {
                Some(old) => *old = entry(),
                None => shown.push(entry()),
            }
            if shown.len() > MAX_TOASTS {
                shown.remove(0);
            }
            drop(shown);
            if let Some(timeout) = note.timeout {
                Timer::single_shot(Duration::from_millis(timeout), move || {
                    // A replacement with the same id brings its own timer.
                    if let Some(panel) = panel()
                        && panel.shown.borrow().iter().any(|e| e.note == note)
                    {
                        panel.close_note(note.id, notify::EXPIRED);
                    }
                });
            }
            self.show_toasts();
        }
        self.show_bell();
    }

    fn close_note(&self, id: u32, reason: u32) {
        let before = self.shown.borrow().len();
        self.shown.borrow_mut().retain(|e| e.note.id != id);
        if self.shown.borrow().len() != before {
            notify::emit_closed(&self.bus, id, reason);
            self.show_toasts();
        }
    }

    fn act(&self, id: u32, action: Option<usize>) {
        let key = self.shown.borrow().iter().find(|e| e.note.id == id).and_then(|e| match action {
            Some(index) => e.note.actions.get(index).map(|a| a.0.clone()),
            None => e.note.default_action.clone(),
        });
        if let Some(key) = key {
            notify::emit_action(&self.bus, id, &key);
        }
        self.close_note(id, notify::DISMISSED);
    }

    fn show_toasts(&self) {
        let shown = self.shown.borrow();
        if shown.is_empty() {
            if let Some(toasts) = self.toasts.take() {
                let _ = toasts.hide();
            }
            return;
        }
        let model = note_model(&shown);
        if let Some(toasts) = &*self.toasts.borrow() {
            toasts.set_notes(model);
            return;
        }
        let config = self.config.borrow().clone();
        let mut options = self.popup_options(false, None, 0);
        options.namespace = "rde-notifications";
        options.keyboard = KeyboardInteractivity::None;
        options.margin = (8, 8, 8, 8);
        let toasts = match rde_layer::create(options, Toasts::new) {
            Ok(toasts) => toasts,
            Err(error) => return log!("notifications: {error}"),
        };
        apply_theme!(&toasts, Theme, &config);
        toasts.set_notes(model);
        toasts.on_close_note(|id| later(move |p| p.close_note(id as u32, notify::DISMISSED)));
        toasts.on_open(|id| later(move |p| p.act(id as u32, None)));
        toasts.on_act(|id, i| later(move |p| p.act(id as u32, Some(i as usize))));
        match toasts.show() {
            Ok(()) => *self.toasts.borrow_mut() = Some(toasts),
            Err(error) => log!("notifications: {error}"),
        }
    }

    fn show_bell(&self) {
        self.with_bar(|bar| {
            bar.set_unread(self.unread.get() as i32);
            bar.set_do_not_disturb(self.config.borrow().panel.do_not_disturb);
        });
    }
}

/// Six weeks of days, so the popup never changes height.
fn month_days(year: i32, month: u32, first_weekday: u32, now: &time::Local) -> Vec<Day> {
    let (last_year, last_month) = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
    let before = (time::weekday(year, month, 1) + 7 - first_weekday) % 7;
    let length = time::days_in_month(year, month);
    let last_length = time::days_in_month(last_year, last_month);
    (0..42)
        .map(|cell| {
            let (number, other_month) = if cell < before {
                (last_length - before + cell + 1, true)
            } else if cell < before + length {
                (cell - before + 1, false)
            } else {
                (cell - before - length + 1, true)
            };
            let today = !other_month && (year, month, number) == (now.year, now.month, now.day);
            Day { number: number as i32, other_month, today }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_grid() {
        let now = time::Local {
            year: 2026,
            month: 12,
            day: 22,
            hour: 0,
            minute: 0,
            second: 0,
            weekday: 2,
        };
        // December 2026 starts on a Tuesday.
        let monday = month_days(2026, 12, 1, &now);
        assert_eq!((monday[0].number, monday[0].other_month), (30, true));
        assert_eq!((monday[1].number, monday[1].other_month), (1, false));
        assert_eq!(monday.iter().filter(|d| d.today).map(|d| d.number).collect::<Vec<_>>(), [22]);
        assert_eq!(month_days(2026, 12, 0, &now)[2].number, 1);
        assert_eq!(monday.len(), 42);
    }
}
