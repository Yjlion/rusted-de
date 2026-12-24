use crate::displays::{self, SCALES};
use crate::keyboards;
use crate::network;
use crate::sound::{self, Devices};
use crate::system::{self, Outcome};
use rde_common::config::{Config, Edge, Theme as Shade, parse_color};
use rde_common::desktop::{self, App as Program};
use rde_common::proxy::{self, Mode, Proxy};
use rde_common::{apply_theme, battery, locale, log, mime, time, xdg};
use rde_connect::bluetooth::{self, Answers};
use rde_connect::network::{
    Absent, Details, Event, Failure, Network as Found, Request, State as NetworkState,
};
use rde_users::{Refusal, valid_name};
use slint::{ComponentHandle, Model as _, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Duration;

const BACKGROUNDS: &str = "/usr/share/backgrounds";

slint::include_modules!();

pub fn page(name: &str) -> Option<Page> {
    Some(match name {
        "" | "appearance" => Page::Appearance,
        "panel" => Page::Panel,
        "language" => Page::Language,
        "keyboard" => Page::Keyboard,
        "display" => Page::Display,
        "sound" => Page::Sound,
        "network" => Page::Network,
        "bluetooth" => Page::Bluetooth,
        "proxy" => Page::Proxy,
        "remote" => Page::Remote,
        "time" => Page::Time,
        "power" => Page::Power,
        "programs" => Page::Programs,
        "users" => Page::Users,
        "about" => Page::About,
        _ => return None,
    })
}

const HANDLERS: [(FileKind, &[&str]); 8] = [
    (
        FileKind::Web,
        &["x-scheme-handler/https", "x-scheme-handler/http", "text/html", "application/xhtml+xml"],
    ),
    (FileKind::Mail, &["x-scheme-handler/mailto"]),
    (FileKind::Text, &["text/plain"]),
    (FileKind::Images, &["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp"]),
    (FileKind::Audio, &["audio/mpeg", "audio/ogg", "audio/flac", "audio/x-wav", "audio/mp4"]),
    (FileKind::Video, &["video/mp4", "video/x-matroska", "video/webm", "video/x-msvideo"]),
    (FileKind::Documents, &["application/pdf"]),
    (FileKind::Folders, &[mime::DIRECTORY]),
];

/// A display change waiting for "Keep".
struct Trial {
    /// Arguments that bring back what was there before.
    undo: String,
    /// The new arguments, saved when kept.
    new: String,
    output: String,
    seconds: i32,
}

struct App {
    window: SettingsWindow,
    config: RefCell<Config>,
    pictures: Vec<PathBuf>,
    layouts: RefCell<Vec<keyboards::Layout>>,
    zones: RefCell<Vec<(String, Vec<String>)>>,
    programs: RefCell<Vec<Program>>,
    /// Ids behind the choices of each kind of file.
    handlers: RefCell<Vec<Vec<String>>>,
    outputs: RefCell<Vec<displays::Output>>,
    trial: RefCell<Option<Trial>>,
    devices: RefCell<Devices>,
    connections: RefCell<Option<Sender<Request>>>,
    network: RefCell<NetworkState>,
    details: RefCell<Details>,
    bluetooth: RefCell<Option<(Sender<bluetooth::Request>, Answers)>>,
    /// Names of the devices, for messages about them.
    devices_near: RefCell<Vec<bluetooth::Device>>,
    /// Runs only while a page shows something that changes by itself.
    timer: Timer,
    message: Timer,
    shown: Cell<Option<Page>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

fn post(action: impl FnOnce(&App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(action));
}

fn strings<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> ModelRc<SharedString> {
    let items = items.into_iter().map(|s| SharedString::from(s.as_ref()));
    ModelRc::new(VecModel::from_iter(items))
}

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

pub fn run(page: Page) -> Result<(), Box<dyn Error>> {
    let config = Config::load();
    let window = SettingsWindow::new()?;
    // Lets the panel find the icon of the window.
    slint::set_xdg_app_id(env!("CARGO_PKG_NAME"))?;
    apply_theme!(&window, Theme, &config);
    let mut pictures = find_pictures();
    // The current one stays selectable wherever it is.
    pictures.extend(config.appearance.wallpaper.clone());
    pictures.sort();
    pictures.dedup();
    let app = Rc::new(App {
        window,
        config: RefCell::new(config),
        pictures,
        layouts: RefCell::default(),
        zones: RefCell::default(),
        programs: RefCell::default(),
        handlers: RefCell::default(),
        outputs: RefCell::default(),
        trial: RefCell::default(),
        devices: RefCell::default(),
        connections: RefCell::default(),
        network: RefCell::default(),
        details: RefCell::default(),
        bluetooth: RefCell::default(),
        devices_near: RefCell::default(),
        timer: Timer::default(),
        message: Timer::default(),
        shown: Cell::new(None),
    });
    APP.set(Some(app.clone()));
    app.connect();
    app.fill();
    app.model().set_page(page);
    app.page_changed();
    let dir = Config::path().parent().map(Path::to_path_buf).unwrap_or_default();
    rde_common::config::watch(dir, "config.toml", || post(App::config_changed));
    app.window.run()?;
    // Closing the window during the countdown does not keep the change.
    app.keep_display(false);
    Ok(())
}

impl App {
    fn model(&self) -> Model<'_> {
        self.window.global::<Model>()
    }

    fn connect(&self) {
        let model = self.model();
        self.window.on_page_changed(|| with(App::page_changed));
        model.on_save(|| with(App::save));
        model.on_pin(|index, on| with(|app| app.pin(index as usize, on)));
        model.on_layout_picked(|index| with(|app| app.show_variants(index as usize)));
        model.on_add_layout(|layout, variant| {
            with(|app| app.add_layout(layout as usize, variant as usize))
        });
        model.on_remove_layout(|index| {
            with(|app| {
                app.change(|config| {
                    if config.input.layouts.len() > 1 {
                        config.input.layouts.remove(index as usize);
                    }
                })
            })
        });
        model.on_raise_layout(|index| {
            with(|app| {
                app.change(|config| {
                    if index > 0 {
                        config.input.layouts.swap(index as usize, index as usize - 1);
                    }
                })
            })
        });
        model.on_change_output(|index, on, mode, scale| {
            with(|app| app.change_output(index as usize, on, mode as usize, scale as usize))
        });
        model.on_keep_display(|keep| with(|app| app.keep_display(keep)));
        model.on_pick_device(|speaker, index| {
            with(|app| {
                app.with_device(speaker, Some(index as usize), |device| {
                    vec!["set-default".into(), device.id.to_string()]
                })
            })
        });
        model.on_set_volume(|speaker, volume| {
            with(|app| {
                app.with_device(speaker, None, |device| {
                    vec!["set-volume".into(), device.id.to_string(), format!("{volume:.2}")]
                })
            })
        });
        model.on_set_muted(|speaker, muted| {
            with(|app| {
                app.with_device(speaker, None, |device| {
                    let muted = u8::from(muted).to_string();
                    vec!["set-mute".into(), device.id.to_string(), muted]
                })
            })
        });
        model.on_scan(|| with(|app| app.scan()));
        model.on_connect(|index, password| {
            with(|app| {
                let network = app.network.borrow().networks.get(index as usize).cloned();
                if let Some(network) = network {
                    app.connecting(&network.name);
                    app.ask(Request::Connect { network, password: password.into() });
                }
            })
        });
        model.on_connect_hidden(|name, password| {
            with(|app| {
                let Some(device) = app.network.borrow().wifi_device.clone() else { return };
                app.connecting(&name);
                app.model().set_task(Task::Busy);
                let (name, password) = (name.into(), password.into());
                app.ask(Request::ConnectHidden { device, name, password });
            })
        });
        model.on_disconnect(|index| {
            with(|app| {
                let network = app.network.borrow().networks.get(index as usize).cloned();
                if let Some(network) = network {
                    app.ask(Request::Disconnect(network.device));
                }
            })
        });
        model.on_forget(|index| {
            with(|app| {
                let network = app.network.borrow().networks.get(index as usize).cloned();
                if let Some(profile) = network.and_then(|network| network.profile) {
                    app.ask(Request::Forget(profile));
                }
            })
        });
        model.on_switch_wifi(|on| with(|app| app.ask(Request::SwitchWifi(on))));
        model.on_plug(|index, on| {
            with(|app| {
                let wire = app.network.borrow().wires.get(index as usize).cloned();
                if let Some(wire) = wire {
                    let (device, profile) = (wire.device, wire.profile);
                    app.ask(if on {
                        Request::Plug { device, profile }
                    } else {
                        Request::Disconnect(device)
                    });
                }
            })
        });
        model.on_read_details(|cable, index| {
            with(|app| {
                let (network, index) = (app.network.borrow().clone(), index as usize);
                let profile = if cable {
                    network.wires.get(index).and_then(|wire| wire.profile.clone())
                } else {
                    network.networks.get(index).and_then(|network| network.profile.clone())
                };
                if let Some(profile) = profile {
                    app.ask(Request::Read(profile));
                }
            })
        });
        model.on_valid_details(|automatic, address, gateway, dns| {
            let (address, gateway, dns) = (address.into(), gateway.into(), dns.into());
            Details { automatic, address, gateway, dns, ..Details::default() }.valid()
        });
        model.on_save_details(|| with(App::save_details));
        model.on_switch_bluetooth(|on| {
            with(|app| {
                app.bluetooth(bluetooth::Request::Switch(on));
                app.bluetooth(bluetooth::Request::Search(on));
            })
        });
        model.on_pair(|path| {
            with(|app| {
                app.busy_with(&path);
                app.bluetooth(bluetooth::Request::Pair(path.into()));
            })
        });
        model.on_connect_device(|path, on| {
            with(|app| {
                app.busy_with(&path);
                let path = path.into();
                app.bluetooth(if on {
                    bluetooth::Request::Connect(path)
                } else {
                    bluetooth::Request::Disconnect(path)
                });
            })
        });
        model.on_remove_device(|path| {
            with(|app| app.bluetooth(bluetooth::Request::Remove(path.into())))
        });
        model.on_answer(|yes, pin| {
            with(|app| {
                app.model().set_bluetooth_question(BluetoothQuestion::None);
                if let Some((_, answers)) = &*app.bluetooth.borrow() {
                    answers.give(yes.then(|| pin.into()));
                }
            })
        });
        model.on_valid_proxy(|text| proxy::address(&text).is_some());
        model.on_valid_exceptions(|text| proxy::exceptions(&text).is_some());
        model.on_proxy_has_login(|text| proxy::has_login(&text));
        model.on_save_proxy(|| with(App::save_proxy));
        model.on_proxy_for_updates(|on| with(|app| app.proxy_for_updates(on)));
        model.on_set_remote(|on| with(|app| app.remote(on, None)));
        model
            .on_set_remote_password(|password| with(|app| app.remote(true, Some(password.into()))));
        model.on_install_remote(|| {
            with(|app| {
                app.work(
                    || system::install("openssh"),
                    |app, outcome| {
                        app.show_outcome(outcome);
                        app.load_remote(true);
                    },
                )
            })
        });
        model.on_region_picked(|index| {
            with(|app| {
                app.model().set_city(0);
                app.show_cities(index as usize);
            })
        });
        model.on_set_timezone(|city| {
            with(|app| {
                let region = app.model().get_region() as usize;
                let zone = app.zones.borrow().get(region).and_then(|(region, cities)| {
                    let city = cities.get(city as usize)?;
                    Some(if region == "Etc" { city.clone() } else { format!("{region}/{city}") })
                });
                if let Some(zone) = zone {
                    app.admin("timezone", zone);
                }
            })
        });
        model.on_set_clock(|date, clock| {
            with(|app| {
                let unix = parse_clock(&date, &clock);
                app.model().set_time_invalid(unix.is_none());
                if let Some(unix) = unix {
                    app.admin("clock", unix.to_string());
                }
            })
        });
        model.on_power(|action| {
            if let Err(error) = desktop::spawn(&["loginctl", action.as_str()]) {
                log!("{action}: {error}");
            }
        });
        model.on_pick_handler(|kind, choice| {
            with(|app| app.pick_handler(kind as usize, choice as usize))
        });
        model.on_color_of(|code| {
            let [r, g, b] = parse_color(&code).unwrap_or_default();
            slint::Color::from_rgb_u8(r, g, b)
        });
        model.on_code_of(|color| {
            format!("#{:02x}{:02x}{:02x}", color.red(), color.green(), color.blue()).into()
        });
        model.on_valid_color(|code| parse_color(&code).is_some());
        model.on_login_for(|name| login_for(&name).into());
        model.on_valid_login(|name| valid_name(&name));
        model.on_add_user(|name, full_name, password, admin| {
            let role = if admin { "admin" } else { "normal" };
            with(|app| app.users(&["add", &name, role, full_name.trim()], &password));
        });
        model.on_rename_user(|name, full_name| {
            with(|app| app.users(&["full-name", &name, full_name.trim()], ""))
        });
        model.on_set_admin(|name, admin| {
            let role = if admin { "admin" } else { "normal" };
            with(|app| app.users(&["role", &name, role], ""));
        });
        model.on_set_password(|name, password| {
            with(|app| app.users(&["password", &name], &password))
        });
        model.on_set_own_password(|password| with(|app| app.users(&["own-password"], &password)));
        model.on_remove_user(|name, delete| {
            let files = if delete { "delete" } else { "keep" };
            with(|app| app.users(&["remove", &name, files], ""));
        });
        model.on_set_hostname(|name| with(|app| app.admin("hostname", name.into())));
        model.on_use_at_login(|what| {
            with(|app| {
                let config = app.config.borrow().clone();
                if what == "language" {
                    app.admin("login-language", locale::current(&config).code.into());
                } else {
                    app.admin("login-keyboard", config.input.layouts.join(","));
                }
            })
        });
    }

    // --- Configuration ---

    fn config_changed(&self) {
        let config = Config::load();
        if *self.config.borrow() != config {
            *self.config.borrow_mut() = config;
            self.applied();
        }
    }

    fn change(&self, change: impl FnOnce(&mut Config)) {
        match Config::update(change) {
            Ok(config) => {
                *self.config.borrow_mut() = config;
                self.applied();
            }
            Err(error) => {
                log!("cannot save the configuration: {error}");
                self.show_task(Task::Failed);
            }
        }
    }

    fn applied(&self) {
        apply_theme!(&self.window, Theme, &self.config.borrow());
        self.fill();
    }

    /// From the configuration to the pages.
    fn fill(&self) {
        let config = self.config.borrow();
        let model = self.model();
        let look = &config.appearance;
        model.set_dark(look.theme == Shade::Dark);
        model.set_accent(look.accent.as_str().into());
        model.set_menu_files(config.menu_bar.files);
        model.set_menu_editor(config.menu_bar.editor);
        model.set_menu_video(config.menu_bar.video);
        model.set_menu_logs(config.menu_bar.logs);
        model.set_menu_viewer(config.menu_bar.viewer);
        model.set_menu_services(config.menu_bar.services);
        model.set_menu_terminal(config.menu_bar.terminal);
        model.set_background(look.background.as_str().into());
        model.set_font_size(look.font_size as i32);
        let names = self.pictures.iter().map(|path| {
            // Those that come with a system have names, not just file names.
            let name =
                if path.starts_with(BACKGROUNDS) { path.file_stem() } else { path.file_name() };
            name.unwrap_or_default().to_string_lossy().as_ref().into()
        });
        model.set_pictures(crate::window::model(
            std::iter::once(self.window.invoke_text_none()).chain(names),
        ));
        let picture = self.pictures.iter().position(|p| Some(p) == look.wallpaper.as_ref());
        model.set_picture(picture.map_or(0, |i| i as i32 + 1));

        model.set_panel_top(config.panel.position == Edge::Top);
        model.set_panel_height(config.panel.height as i32);
        model.set_clock_24h(config.panel.clock_24h);
        model.set_quiet(config.panel.do_not_disturb);
        model.set_keyboard_button(config.panel.keyboard_button);
        model.set_network_button(config.panel.network_button);
        model.set_bluetooth_button(config.panel.bluetooth_button);
        let pinned = self.programs.borrow();
        model.set_pinned(crate::window::model(pinned.iter().map(|program| Pinned {
            name: program.name.as_str().into(),
            on: config.panel.favorites.contains(&program.id),
        })));

        let system = locale::from_environment().name;
        let names = locale::LANGUAGES.iter().map(|l| l.name);
        model.set_languages(strings(std::iter::once(system).chain(names)));
        let notes = locale::LANGUAGES.iter().map(|l| l.english);
        model.set_language_notes(strings(std::iter::once("").chain(notes)));
        let language = locale::LANGUAGES.iter().position(|l| l.code == config.language);
        model.set_language(language.map_or(0, |i| i as i32 + 1));

        let input = &config.input;
        let layouts = self.layouts.borrow();
        model.set_layouts(crate::window::model(input.layouts.iter().map(|code| Layout {
            name: keyboards::name(code, &layouts).into(),
            code: code.as_str().into(),
        })));
        model.set_repeat_delay(input.repeat_delay as i32);
        model.set_repeat_rate(input.repeat_rate as i32);
        model.set_pointer_speed(input.pointer_speed);
        model.set_natural_scroll(input.natural_scroll);
        model.set_tap(input.tap_to_click);
        model.set_left_handed(input.left_handed);
        model.set_gpu(config.display.gpu);
        model.set_screen_off(config.power.screen_off as i32);
        model.set_lock(config.power.lock);
        model.set_can_lock(desktop::in_path("rde-lock"));
    }

    /// From the pages to the configuration.
    fn save(&self) {
        let model = self.model();
        let picture = usize::try_from(model.get_picture() - 1).ok();
        let picture = picture.and_then(|i| self.pictures.get(i)).cloned();
        let language = usize::try_from(model.get_language() - 1).ok();
        let language = language.and_then(|i| locale::LANGUAGES.get(i)).map_or("", |l| l.code);
        self.change(|config| {
            let look = &mut config.appearance;
            look.theme = if model.get_dark() { Shade::Dark } else { Shade::Light };
            look.accent = model.get_accent().into();
            config.menu_bar.files = model.get_menu_files();
            config.menu_bar.editor = model.get_menu_editor();
            config.menu_bar.video = model.get_menu_video();
            config.menu_bar.logs = model.get_menu_logs();
            config.menu_bar.viewer = model.get_menu_viewer();
            config.menu_bar.services = model.get_menu_services();
            config.menu_bar.terminal = model.get_menu_terminal();
            look.background = model.get_background().into();
            look.font_size = model.get_font_size().clamp(8, 40) as u32;
            look.wallpaper = picture;
            let panel = &mut config.panel;
            panel.position = if model.get_panel_top() { Edge::Top } else { Edge::Bottom };
            panel.height = model.get_panel_height().clamp(20, 100) as u32;
            panel.clock_24h = model.get_clock_24h();
            panel.do_not_disturb = model.get_quiet();
            panel.keyboard_button = model.get_keyboard_button();
            panel.network_button = model.get_network_button();
            panel.bluetooth_button = model.get_bluetooth_button();
            config.language = language.into();
            let input = &mut config.input;
            input.repeat_delay = model.get_repeat_delay().clamp(100, 2000) as u32;
            input.repeat_rate = model.get_repeat_rate().clamp(1, 100) as u32;
            input.pointer_speed = model.get_pointer_speed();
            input.natural_scroll = model.get_natural_scroll();
            input.tap_to_click = model.get_tap();
            input.left_handed = model.get_left_handed();
            config.display.gpu = model.get_gpu();
            config.power.screen_off = model.get_screen_off().max(0) as u32;
            config.power.lock = model.get_lock();
        });
    }

    // --- Pages: loaded when first shown ---

    fn page_changed(&self) {
        let page = self.model().get_page();
        let before = self.shown.replace(Some(page));
        if before == Some(page) {
            return;
        }
        if before == Some(Page::Bluetooth) {
            // When the window is closed instead, BlueZ ends both after a while.
            self.bluetooth(bluetooth::Request::Search(false));
        }
        self.timer.stop();
        match page {
            Page::Panel => {
                self.load_programs();
                self.fill();
            }
            Page::Keyboard => self.load_layouts(),
            Page::Display => self.load_outputs(),
            Page::Sound => self.load_sound(),
            Page::Network => {
                self.show_wires();
                self.scan();
                self.every(4, || with(|app| app.ask(Request::Refresh)));
            }
            Page::Bluetooth => {
                self.bluetooth(bluetooth::Request::Refresh);
                self.bluetooth(bluetooth::Request::Search(true));
            }
            Page::Proxy => self.load_proxy(),
            Page::Remote => {
                self.load_remote(true);
                // The address may come later.
                self.every(5, || with(|app| app.load_remote(false)));
            }
            Page::Time => {
                self.load_zones();
                self.show_time();
                self.every(1, || with(App::show_time));
            }
            Page::Power => {
                self.show_battery();
                self.every(20, || with(App::show_battery));
            }
            Page::Programs => {
                self.load_programs();
                self.load_handlers();
            }
            Page::Users => self.load_users(),
            Page::About => self.load_about(),
            Page::Appearance | Page::Language => {}
        }
    }

    fn every(&self, seconds: u64, action: fn()) {
        self.timer.start(TimerMode::Repeated, Duration::from_secs(seconds), action);
    }

    fn load_programs(&self) {
        if self.programs.borrow().is_empty() {
            let mut programs = desktop::all(locale::current(&self.config.borrow()));
            programs.retain(|p| !p.hidden);
            programs.sort_by_key(|p| p.name.to_lowercase());
            *self.programs.borrow_mut() = programs;
        }
    }

    fn pin(&self, index: usize, on: bool) {
        let Some(id) = self.programs.borrow().get(index).map(|p| p.id.clone()) else { return };
        self.change(|config| {
            let favorites = &mut config.panel.favorites;
            favorites.retain(|f| *f != id);
            if on {
                favorites.push(id);
            }
        });
    }

    fn load_layouts(&self) {
        if self.layouts.borrow().is_empty() {
            *self.layouts.borrow_mut() = keyboards::all();
            let layouts = self.layouts.borrow();
            self.model().set_layout_choices(strings(layouts.iter().map(|l| &l.name)));
            drop(layouts);
            self.show_variants(0);
            self.fill();
        }
    }

    fn show_variants(&self, layout: usize) {
        let layouts = self.layouts.borrow();
        let variants = layouts.get(layout).map(|l| l.variants.as_slice()).unwrap_or_default();
        let names = variants.iter().map(|(_, name)| SharedString::from(name.as_str()));
        let standard = std::iter::once(self.window.invoke_text_standard());
        self.model().set_variant_choices(model(standard.chain(names)));
        self.model().set_variant_choice(0);
    }

    fn add_layout(&self, layout: usize, variant: usize) {
        let code = {
            let layouts = self.layouts.borrow();
            let Some(layout) = layouts.get(layout) else { return };
            match variant.checked_sub(1).and_then(|i| layout.variants.get(i)) {
                Some((variant, _)) => format!("{}({variant})", layout.code),
                None => layout.code.clone(),
            }
        };
        self.change(|config| {
            if !config.input.layouts.contains(&code) && config.input.layouts.len() < 8 {
                config.input.layouts.push(code);
            }
        });
    }

    // --- Displays ---

    fn load_outputs(&self) {
        let outputs = displays::list();
        let percent = |scale: &f64| format!("{:.0}%", scale * 100.0);
        self.model().set_outputs(model(outputs.iter().map(|output| Output {
            name: output.name.as_str().into(),
            description: output.description.as_deref().unwrap_or_default().into(),
            on: output.enabled,
            modes: strings(output.mode_names()),
            mode: output.mode() as i32,
            scales: strings(SCALES.iter().map(percent)),
            scale: output.scale() as i32,
        })));
        *self.outputs.borrow_mut() = outputs;
    }

    fn change_output(&self, index: usize, on: bool, mode: usize, scale: usize) {
        // A second change during the countdown settles the first one.
        self.keep_display(false);
        {
            let outputs = self.outputs.borrow();
            let Some(output) = outputs.get(index) else { return };
            let last = outputs.iter().filter(|o| o.enabled).count() == 1;
            if !on && last && output.enabled {
                drop(outputs);
                return self.load_outputs();
            }
            let trial = Trial {
                undo: output.arguments(output.enabled, output.mode(), output.scale()),
                new: output.arguments(on, mode, scale),
                output: output.name.clone(),
                seconds: 15,
            };
            if !displays::apply(&trial.new) {
                self.show_task(Task::Failed);
                return;
            }
            *self.trial.borrow_mut() = Some(trial);
        }
        self.model().set_seconds_left(15);
        self.model().set_confirming(true);
        self.every(1, || with(App::count_down));
        self.load_outputs();
    }

    fn count_down(&self) {
        let left = {
            let mut trial = self.trial.borrow_mut();
            let Some(trial) = trial.as_mut() else { return };
            trial.seconds -= 1;
            trial.seconds
        };
        self.model().set_seconds_left(left);
        if left <= 0 {
            self.keep_display(false);
        }
    }

    fn keep_display(&self, keep: bool) {
        let Some(trial) = self.trial.borrow_mut().take() else { return };
        self.timer.stop();
        self.model().set_confirming(false);
        if keep {
            let own = format!("--output {} ", trial.output);
            self.change(|config| {
                config.display.outputs.retain(|line| !line.starts_with(&own));
                config.display.outputs.push(trial.new);
            });
        } else {
            displays::apply(&trial.undo);
        }
        self.load_outputs();
    }

    // --- Sound ---

    fn load_sound(&self) {
        let devices = sound::devices();
        let model = self.model();
        model.set_sound_available(devices.is_some());
        let devices = devices.unwrap_or_default();
        let current = |list: &[sound::Device]| list.iter().position(|d| d.default);
        model.set_speakers(strings(devices.speakers.iter().map(|d| &d.name)));
        let speaker = current(&devices.speakers);
        model.set_speaker(speaker.map_or(-1, |i| i as i32));
        if let Some(device) = speaker.map(|i| &devices.speakers[i]) {
            model.set_speaker_volume(device.volume);
            model.set_speaker_muted(device.muted);
        }
        model.set_microphones(strings(devices.microphones.iter().map(|d| &d.name)));
        let microphone = current(&devices.microphones);
        model.set_microphone(microphone.map_or(-1, |i| i as i32));
        if let Some(device) = microphone.map(|i| &devices.microphones[i]) {
            model.set_microphone_volume(device.volume);
            model.set_microphone_muted(device.muted);
        }
        *self.devices.borrow_mut() = devices;
    }

    /// Runs `wpctl` for one device, or for the default one.
    fn with_device(
        &self,
        speaker: bool,
        index: Option<usize>,
        arguments: impl FnOnce(&sound::Device) -> Vec<String>,
    ) {
        let arguments = {
            let devices = self.devices.borrow();
            let list = if speaker { &devices.speakers } else { &devices.microphones };
            let device = match index {
                Some(index) => list.get(index),
                None => list.iter().find(|d| d.default),
            };
            let Some(device) = device else { return };
            arguments(device)
        };
        sound::control(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
        self.load_sound();
    }

    // --- Network ---

    fn ask(&self, request: Request) {
        // They would pile up behind a connection attempt.
        if matches!(request, Request::Refresh) && !self.model().get_connecting().is_empty() {
            return;
        }
        let mut connections = self.connections.borrow_mut();
        let sender = connections.get_or_insert_with(|| {
            rde_connect::network::start(|event| {
                post(move |app| match event {
                    Event::State(state) => app.show_network(state),
                    Event::Connected(result) => app.connected(result),
                    Event::Details(details) => app.show_details(details),
                    Event::Saved(result) => app.saved(result),
                })
            })
        });
        let _ = sender.send(request);
    }

    fn scan(&self) {
        self.model().set_scanning(true);
        self.ask(Request::Scan);
        // Nobody says when it is finished.
        Timer::single_shot(Duration::from_secs(6), || {
            with(|app| {
                app.model().set_scanning(false);
                app.ask(Request::Refresh);
            })
        });
    }

    fn connecting(&self, name: &str) {
        self.model().set_connecting(name.into());
        self.model().set_connect_failed(ConnectFailed::None);
    }

    fn connected(&self, result: Result<(), Failure>) {
        let model = self.model();
        let name = model.get_connecting();
        model.set_connecting("".into());
        model.set_connect_failed(match result {
            Ok(()) => ConnectFailed::None,
            Err(Failure::Password) => ConnectFailed::Password,
            Err(Failure::NotFound) => ConnectFailed::NotFound,
            Err(Failure::NotAllowed) => ConnectFailed::NotAllowed,
            Err(Failure::Other) => ConnectFailed::Other,
        });
        // A hidden network has no row that could tell.
        if model.get_task() == Task::Busy {
            log!("{name}: {result:?}");
            self.saved(result);
        }
    }

    fn saved(&self, result: Result<(), Failure>) {
        self.show_task(match result {
            Ok(()) => Task::Done,
            Err(Failure::NotAllowed) => Task::NotAllowed,
            Err(_) => Task::Failed,
        });
    }

    fn show_details(&self, details: Details) {
        let model = self.model();
        model.set_details_automatic(details.automatic);
        model.set_details_address(details.address.as_str().into());
        model.set_details_gateway(details.gateway.as_str().into());
        model.set_details_dns(details.dns.as_str().into());
        model.set_details_autoconnect(details.autoconnect);
        model.set_details_name(details.name.as_str().into());
        *self.details.borrow_mut() = details;
    }

    fn save_details(&self) {
        let model = self.model();
        let details = Details {
            automatic: model.get_details_automatic(),
            address: model.get_details_address().trim().into(),
            gateway: model.get_details_gateway().trim().into(),
            dns: model.get_details_dns().into(),
            autoconnect: model.get_details_autoconnect(),
            ..self.details.borrow().clone()
        };
        model.set_details_name("".into());
        model.set_task(Task::Busy);
        self.ask(Request::Save(details));
    }

    /// Those of NetworkManager can be changed; others are only shown.
    fn show_wires(&self) {
        let network = self.network.borrow();
        let managed = network.wires.iter().map(|wire| Wire {
            name: wire.name.as_str().into(),
            plugged: wire.plugged,
            connected: wire.connected,
            managed: true,
            address: wire.address.as_str().into(),
        });
        let mut others = network::wires();
        others.retain(|wire| {
            let known = network.wires.iter().any(|w| w.name == wire.name);
            !known && !(wire.wireless && network.has_wifi)
        });
        let others = others.into_iter().map(|wire| Wire {
            name: wire.name.into(),
            plugged: wire.plugged,
            connected: !wire.address.is_empty(),
            managed: false,
            address: wire.address.into(),
        });
        let rows: Vec<Wire> = managed.chain(others).collect();
        if !self.model().get_wires().iter().eq(rows.iter().cloned()) {
            self.model().set_wires(model(rows));
        }
    }

    fn show_network(&self, state: Result<NetworkState, Absent>) {
        let window_model = self.model();
        window_model.set_wifi(match &state {
            Ok(state) if state.has_wifi => Wifi::Ready,
            Ok(_) => Wifi::NoDevice,
            Err(Absent::NotRunning) => Wifi::NotRunning,
            Err(Absent::NotAllowed) => Wifi::NotAllowed,
        });
        let state = state.unwrap_or_default();
        if window_model.get_wifi_switch().row_data(0) != Some(state.wifi_on) {
            window_model.set_wifi_switch(model([state.wifi_on]));
        }
        window_model.set_wifi_blocked(state.wifi_blocked);
        let old = self.network.replace(state);
        self.show_wires();
        let network = self.network.borrow();
        // Replacing the rows would throw away a password being typed.
        if old.networks == network.networks {
            return;
        }
        let rows: Vec<Network> = network.networks.iter().map(row).collect();
        let shown = window_model.get_networks();
        let same = shown.row_count() == rows.len()
            && shown.iter().zip(&rows).all(|(old, new)| old.name == new.name);
        if same {
            rows.into_iter().enumerate().for_each(|(i, row)| shown.set_row_data(i, row));
        } else {
            window_model.set_networks(model(rows));
        }
    }

    // --- Bluetooth ---

    fn bluetooth(&self, request: bluetooth::Request) {
        let mut connection = self.bluetooth.borrow_mut();
        let (sender, _) = connection.get_or_insert_with(|| {
            let connection = bluetooth::start(|event| post(|app| app.bluetooth_event(event)));
            let changes = connection.0.clone();
            bluetooth::on_change(move || {
                let _ = changes.send(bluetooth::Request::Refresh);
            });
            connection
        });
        let _ = sender.send(request);
    }

    fn busy_with(&self, device: &str) {
        self.model().set_bluetooth_busy(device.into());
        self.model().set_bluetooth_failed(BluetoothFailed::None);
    }

    fn device_name(&self, path: &str) -> SharedString {
        let devices = self.devices_near.borrow();
        let device = devices.iter().find(|device| device.path == path);
        device.map(|device| device.name.as_str()).unwrap_or_default().into()
    }

    fn bluetooth_event(&self, event: bluetooth::Event) {
        use bluetooth::{Absent, Event, Failure, Question};
        let model = self.model();
        match event {
            Event::State(Ok(state)) => self.show_devices(state),
            Event::State(Err(problem)) => model.set_bluetooth(match problem {
                Absent::NotRunning => Bluetooth::NotRunning,
                Absent::NoAdapter => Bluetooth::NoAdapter,
            }),
            Event::Ask { device, question } => {
                let (kind, number) = match question {
                    Question::Compare(number) => (BluetoothQuestion::Compare, number),
                    Question::Show(number) => (BluetoothQuestion::Show, number),
                    Question::Pin => (BluetoothQuestion::Pin, String::new()),
                    Question::Allow => (BluetoothQuestion::Allow, String::new()),
                };
                model.set_bluetooth_asking(self.device_name(&device));
                model.set_bluetooth_number(number.into());
                model.set_bluetooth_question(kind);
            }
            Event::AskNoMore => model.set_bluetooth_question(BluetoothQuestion::None),
            Event::Finished { device, result } => {
                model.set_bluetooth_busy("".into());
                model.set_bluetooth_failed_name(self.device_name(&device));
                model.set_bluetooth_failed(match result {
                    Ok(()) => BluetoothFailed::None,
                    Err(Failure::Refused) => BluetoothFailed::Refused,
                    Err(Failure::NotThere) => BluetoothFailed::NotThere,
                    Err(Failure::Other) => BluetoothFailed::Other,
                });
            }
        }
    }

    fn show_devices(&self, state: bluetooth::State) {
        let window_model = self.model();
        window_model.set_bluetooth(Bluetooth::Ready);
        window_model.set_bluetooth_name(state.name.into());
        if window_model.get_bluetooth_switch().row_data(0) != Some(state.on) {
            window_model.set_bluetooth_switch(model([state.on]));
        }
        // A search reports every change of a signal.
        if *self.devices_near.borrow() == state.devices {
            return;
        }
        let (own, new): (Vec<_>, Vec<_>) =
            state.devices.iter().map(device_row).partition(|device| device.paired);
        window_model.set_own_devices(model(own));
        window_model.set_new_devices(model(new));
        *self.devices_near.borrow_mut() = state.devices;
    }

    // --- Date and time ---

    fn load_zones(&self) {
        if !self.zones.borrow().is_empty() {
            return;
        }
        let zones = system::zones();
        self.model().set_regions(strings(zones.iter().map(|(region, _)| region)));
        let current = system::current_zone().unwrap_or_default();
        let (region, city) = current.split_once('/').unwrap_or(("Etc", "UTC"));
        let region = zones.iter().position(|(r, _)| r == region);
        let city = region.and_then(|r| zones[r].1.iter().position(|c| c == city));
        *self.zones.borrow_mut() = zones;
        self.model().set_region(region.unwrap_or(0) as i32);
        self.show_cities(region.unwrap_or(0));
        self.model().set_city(city.unwrap_or(0) as i32);
        let now = time::now();
        self.model().set_new_date(now.date().into());
        self.model().set_new_time(now.clock(true).into());
    }

    fn show_cities(&self, region: usize) {
        let zones = self.zones.borrow();
        let cities = zones.get(region).map(|z| z.1.as_slice()).unwrap_or_default();
        self.model().set_cities(strings(cities.iter().map(|c| c.replace('_', " "))));
    }

    fn show_time(&self) {
        time::follow_zone();
        let now = time::now();
        let clock = now.clock(self.config.borrow().panel.clock_24h);
        self.model().set_now(slint::format!("{}  {clock}", now.date()));
    }

    // --- Power, programs, about ---

    fn show_battery(&self) {
        let battery = battery::battery();
        self.model().set_battery(battery.map_or(-1, |b| b.percent));
        self.model().set_charging(battery.is_some_and(|b| b.charging));
    }

    fn load_handlers(&self) {
        let programs = desktop::all(locale::current(&self.config.borrow()));
        let found: Vec<Vec<&Program>> =
            HANDLERS.iter().map(|(_, types)| mime::apps_for(types[0], &programs)).collect();
        self.model().set_handlers(model(HANDLERS.iter().zip(&found).map(|((kind, _), apps)| {
            Handler { kind: *kind, options: strings(apps.iter().map(|a| &a.name)), index: 0 }
        })));
        *self.handlers.borrow_mut() =
            found.iter().map(|apps| apps.iter().map(|a| a.id.clone()).collect()).collect();
    }

    fn pick_handler(&self, kind: usize, choice: usize) {
        {
            let handlers = self.handlers.borrow();
            let Some(id) = handlers.get(kind).and_then(|ids| ids.get(choice)) else { return };
            for mime in HANDLERS[kind].1 {
                if let Err(error) = mime::set_default(mime, id) {
                    log!("cannot save the default program: {error}");
                    self.show_task(Task::Failed);
                    return;
                }
            }
        }
        self.load_handlers();
    }

    fn load_about(&self) {
        let about = system::about();
        let model = self.model();
        model.set_version(env!("CARGO_PKG_VERSION").into());
        model.set_system(about.system.into());
        model.set_kernel(about.kernel.into());
        model.set_processor(about.processor.into());
        model.set_memory(about.memory.into());
        model.set_disk(about.disk.into());
        model.set_hostname(about.hostname.into());
    }

    // --- Changes by an administrator ---

    /// Runs something that asks for permission, one at a time.
    fn work<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&App, T) + Send + 'static,
    ) {
        if self.model().get_task() == Task::Busy {
            return;
        }
        self.message.stop();
        self.model().set_task(Task::Busy);
        std::thread::spawn(move || {
            let result = work();
            post(move |app| done(app, result));
        });
    }

    fn show_outcome(&self, outcome: Outcome) {
        self.show_task(match outcome {
            Outcome::Done => Task::Done,
            Outcome::Refused => Task::Refused,
            Outcome::Failed => Task::Failed,
        });
    }

    fn load_proxy(&self) {
        let model = self.model();
        let proxy = self.config.borrow().proxy.clone();
        model.set_proxy_mode(match proxy.mode {
            Mode::Inherit => 0,
            Mode::None => 1,
            Mode::Manual => 2,
        });
        model.set_proxy_http(proxy.http.into());
        model.set_proxy_https(proxy.https.into());
        model.set_proxy_all(proxy.all.into());
        model.set_proxy_exceptions(proxy.exceptions.replace(',', ", ").into());
        let lines = proxy::NAMES.iter().zip(proxy::inherited()).filter(|(_, v)| !v.is_empty());
        let lines =
            lines.map(|(name, value)| format!("{name}={}", proxy::without_password(&value)));
        model.set_proxy_inherited(strings(lines));
        let system = Config::load_from(Path::new(Config::SYSTEM)).proxy;
        model.set_proxy_updates(crate::window::model([system.mode == Mode::Manual]));
    }

    fn save_proxy(&self) {
        let model = self.model();
        let new = Proxy {
            mode: match model.get_proxy_mode() {
                0 => Mode::Inherit,
                1 => Mode::None,
                _ => Mode::Manual,
            },
            http: model.get_proxy_http().into(),
            https: model.get_proxy_https().into(),
            all: model.get_proxy_all().into(),
            exceptions: model.get_proxy_exceptions().into(),
        };
        if let Some(new) = new.valid() {
            self.change(|config| config.proxy = new);
            self.load_proxy();
            // Without a question: the switch says that it follows.
            self.show_task(Task::Done);
        }
    }

    /// The software program works for the whole computer and has settings of its own.
    fn proxy_for_updates(&self, on: bool) {
        let proxy = self.config.borrow().proxy.clone();
        let [http, https] = match proxy.mode {
            Mode::Manual => [proxy.http, proxy.https],
            Mode::Inherit => {
                let [http, https, ..] = proxy::inherited();
                [http, https]
            }
            Mode::None => Default::default(),
        };
        let value = if on { format!("{http},{https}") } else { "none".into() };
        if on && (value == "," || proxy::has_login(&value)) {
            self.show_task(Task::Failed);
            return self.load_proxy();
        }
        self.admin("proxy", value);
    }

    fn load_remote(&self, again: bool) {
        let model = self.model();
        let server = rde_services::find(rde_services::SSH);
        let remote = match server {
            None => Remote::NotInstalled,
            Some(server) if server.runs() => Remote::On,
            Some(_) => Remote::Off,
        };
        if again || model.get_remote() != remote {
            model.set_remote_switch(crate::window::model([remote == Remote::On]));
        }
        model.set_remote(remote);
        model.set_can_install(Path::new(system::PACKAGES).exists());
        if remote != Remote::On {
            return;
        }
        let user = std::env::var("USER").unwrap_or_default();
        let addresses = network::wires().into_iter().map(|wire| wire.address);
        let commands: Vec<String> = addresses
            .filter(|address| !address.is_empty())
            .map(|address| format!("ssh {user}@{address}"))
            .collect();
        // A new model would take the cursor out of the field.
        let old: Vec<String> = model.get_remote_commands().iter().map(String::from).collect();
        if old != commands {
            model.set_remote_commands(strings(&commands));
        }
        if model.get_remote_fingerprint().is_empty() {
            model.set_remote_fingerprint(system::fingerprint().into());
        }
    }

    /// With a password that one is set first.
    fn remote(&self, on: bool, password: Option<String>) {
        use rde_services::Outcome as Service;
        let work = move || {
            if let Some(password) = password {
                match system::users(&["own-password".into()], &password) {
                    Ok(Outcome::Done) => {}
                    Ok(Outcome::Refused) => return Service::Cancelled,
                    _ => return Service::Failed("the password was not changed".into()),
                }
            }
            rde_services::call(&["ssh", if on { "on" } else { "off" }])
        };
        self.work(work, move |app, outcome| {
            let model = app.model();
            let known = Service::Refused(rde_services::Refusal::KnownPassword);
            model.set_remote_password(outcome == known);
            if outcome == known {
                model.set_task(Task::Idle);
            } else {
                app.show_task(match outcome {
                    Service::Done => Task::Done,
                    Service::Cancelled => Task::Refused,
                    Service::Refused(refusal) => {
                        log!("remote login: {refusal}");
                        Task::Failed
                    }
                    Service::Failed(reason) => {
                        log!("remote login: {reason}");
                        Task::Failed
                    }
                });
            }
            app.load_remote(true);
        });
    }

    fn admin(&self, command: &'static str, value: String) {
        if self.model().get_task() == Task::Busy {
            return;
        }
        self.message.stop();
        self.model().set_task(Task::Busy);
        std::thread::spawn(move || {
            let outcome = system::admin(command, &value);
            post(move |app| {
                app.show_task(match outcome {
                    Outcome::Done => Task::Done,
                    Outcome::Refused => Task::Refused,
                    Outcome::Failed => Task::Failed,
                });
                match command {
                    "hostname" => app.load_about(),
                    "timezone" | "clock" => app.show_time(),
                    "proxy" => app.load_proxy(),
                    _ => {}
                }
            });
        });
    }

    fn load_users(&self) {
        let own = rustix::process::getuid().as_raw();
        self.model().set_people(model(rde_users::list().into_iter().map(|user| Person {
            name: user.name.into(),
            full_name: user.full_name.into(),
            admin: user.admin,
            you: user.uid == own,
        })));
    }

    fn users(&self, arguments: &[&str], password: &str) {
        if self.model().get_task() == Task::Busy {
            return;
        }
        self.message.stop();
        self.model().set_task(Task::Busy);
        let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
        let password = password.to_string();
        std::thread::spawn(move || {
            let outcome = system::users(&arguments, &password);
            post(move |app| {
                app.show_task(match outcome {
                    Ok(Outcome::Done) => Task::Done,
                    Ok(Outcome::Refused) => Task::Refused,
                    Ok(Outcome::Failed) => Task::Failed,
                    Err(refusal) => match refusal {
                        Refusal::Exists => Task::UsersExists,
                        Refusal::Unknown => Task::UsersUnknown,
                        Refusal::LastAdmin => Task::UsersLastAdmin,
                        Refusal::Yourself => Task::UsersYourself,
                        Refusal::LoggedIn => Task::UsersLoggedIn,
                        Refusal::Home => Task::UsersHome,
                        Refusal::BadPassword => Task::UsersBadPassword,
                    },
                });
                // Also puts a switch back that could not be moved.
                app.load_users();
            });
        });
    }

    fn show_task(&self, task: Task) {
        self.model().set_task(task);
        self.message.start(TimerMode::SingleShot, Duration::from_secs(5), || {
            with(|app| app.model().set_task(Task::Idle))
        });
    }
}

fn device_row(device: &bluetooth::Device) -> BluetoothDevice {
    use bluetooth::Kind;
    BluetoothDevice {
        path: device.path.as_str().into(),
        name: device.name.as_str().into(),
        kind: match device.kind {
            Kind::Headphones => DeviceKind::Headphones,
            Kind::Keyboard => DeviceKind::Keyboard,
            Kind::Mouse => DeviceKind::Mouse,
            Kind::Phone => DeviceKind::Phone,
            Kind::Computer => DeviceKind::Computer,
            Kind::Other => DeviceKind::Other,
        },
        paired: device.paired,
        connected: device.connected,
        battery: device.battery.map_or(-1, |percent| percent as i32),
    }
}

fn row(network: &Found) -> Network {
    Network {
        name: network.name.as_str().into(),
        secured: network.secured,
        enterprise: network.enterprise,
        connected: network.connected,
        known: network.profile.is_some(),
        strength: network.strength,
    }
}

fn parse_clock(date: &str, clock: &str) -> Option<i64> {
    let numbers = |text: &str, separator| {
        text.trim()
            .split(separator)
            .map(|n| n.trim().parse::<u32>().ok())
            .collect::<Option<Vec<_>>>()
    };
    let [year, month, day] = numbers(date, '-')?[..] else { return None };
    let [hour, minute] = numbers(clock, ':')?[..] else { return None };
    if !(2020..2100).contains(&year) {
        return None;
    }
    time::to_unix(year as i32, month, day, hour, minute)
}

/// `Zoë Müller` becomes `zoe`; empty if there is nothing to go by.
fn login_for(full_name: &str) -> String {
    const ACCENTS: [(&str, &str); 9] = [
        ("àáâãåāă", "a"),
        ("çćč", "c"),
        ("èéêëēě", "e"),
        ("ìíîïī", "i"),
        ("ñńň", "n"),
        ("òóôõøō", "o"),
        ("ùúûū", "u"),
        ("ýÿ", "y"),
        ("šś", "s"),
    ];
    let first = full_name.split_whitespace().next().unwrap_or_default().to_lowercase();
    let mut name = String::new();
    for c in first.chars() {
        match c {
            'ä' => name.push_str("ae"),
            'ö' => name.push_str("oe"),
            'ü' => name.push_str("ue"),
            'ß' => name.push_str("ss"),
            _ => match ACCENTS.iter().find(|(letters, _)| letters.contains(c)) {
                Some((_, plain)) => name.push_str(plain),
                None => name.push(c),
            },
        }
    }
    name.retain(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    name.truncate(32);
    if valid_name(&name) { name } else { String::new() }
}

fn find_pictures() -> Vec<PathBuf> {
    let entries = |dir: &Path| -> Vec<PathBuf> {
        let dir = std::fs::read_dir(dir);
        dir.into_iter().flatten().flatten().map(|entry| entry.path()).collect()
    };
    let system = entries(Path::new(BACKGROUNDS));
    // Packages with wallpapers bring a folder of their own.
    let packages = system.iter().filter(|path| path.is_dir()).flat_map(|dir| entries(dir));
    packages
        .chain(system.iter().cloned())
        .chain(entries(&xdg::user_dir("PICTURES")))
        .filter(|path| {
            let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            ["jpg", "jpeg", "png", "webp"].contains(&extension.as_str())
        })
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_names() {
        for (full, login) in [
            ("Zoë Müller", "zoe"),
            ("Jörg", "joerg"),
            ("Anna-Lena X", "anna-lena"),
            ("Анна", ""),
            ("7of9", ""),
            ("", ""),
        ] {
            assert_eq!(login_for(full), login, "{full}");
        }
    }

    #[test]
    fn clock_input() {
        assert!(parse_clock("2026-12-22", " 9:05").is_some());
        for (date, clock) in [
            ("2026-02-30", "1:00"),
            ("1999-01-01", "1:00"),
            ("x", "1:00"),
            ("2026-1-1", "25:00"),
            ("2026-1-1", ""),
        ] {
            assert_eq!(parse_clock(date, clock), None, "{date} {clock}");
        }
    }
}
