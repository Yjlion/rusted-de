//! Shows the services of OpenRC and changes them through `rde-rc`.

use crate::{ServiceNote as Note, ServiceRow, ServiceState, ServicesWindow, common, themed};
use rde_common::config::Config;
use rde_common::{desktop, log};
use rde_services::{Outcome, Refusal, Service, State};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::path::Path;
use std::rc::Rc;

/// Stopping one of these may cut the connection somebody is using right now.
const NETWORK: [&str; 8] = [
    "connman",
    "dhcpcd",
    "iwd",
    "networking",
    "networkmanager",
    "sshd",
    "wpa_cli",
    "wpa_supplicant",
];

struct App {
    window: ServicesWindow,
    services: RefCell<Vec<Service>>,
    shown: RefCell<Vec<ServiceRow>>,
    search: RefCell<String>,
    /// Waits for an answer: what to do with which service.
    question: RefCell<Option<(String, String)>>,
    busy: Cell<bool>,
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

pub fn run(arguments: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let window = ServicesWindow::new()?;
    slint::set_xdg_app_id("rde-services")?;
    let config = Config::load();
    themed!(&window, &config);
    window.set_menu_bar(config.menu_bar.services);
    let app = Rc::new(App {
        window,
        services: RefCell::default(),
        shown: RefCell::default(),
        search: RefCell::default(),
        question: RefCell::default(),
        busy: Cell::new(false),
    });
    APP.set(Some(app.clone()));
    app.connect();
    app.load(true);
    if let Some(name) = arguments.first() {
        let name = slint::SharedString::from(name.to_string_lossy().as_ref());
        app.window.set_open_name(name.clone());
        app.window.invoke_set_search(name);
    }
    // Services also start and stop without this window.
    let watcher = common::Watcher::new(|| post(|app| app.load(false)));
    match &watcher {
        Ok(watcher) => {
            for folder in ["/run/openrc/started", "/run/openrc/failed", "/run/openrc/starting"] {
                watcher.add(Path::new(folder));
            }
        }
        Err(error) => log!("cannot watch the services: {error}"),
    }
    common::on_settings(|config| {
        with(|app| {
            themed!(&app.window, &config);
            app.window.set_menu_bar(config.menu_bar.services);
        })
    });
    Ok(app.window.run()?)
}

fn row(service: &Service) -> ServiceRow {
    ServiceRow {
        name: service.name.as_str().into(),
        description: service.description.as_str().into(),
        state: match service.state {
            State::Stopped => ServiceState::Stopped,
            State::Started => ServiceState::Started,
            State::Changing => ServiceState::Changing,
            State::Failed => ServiceState::Failed,
            State::Crashed => ServiceState::Crashed,
        },
        enabled: !service.levels.is_empty(),
        needed: service.needed,
    }
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_menu_bar_switched(|shown| {
            common::save_settings(|config| config.menu_bar.services = shown)
        });
        window.on_quit(|| with(|app| common::close(&app.window)));
        window.on_search(|text| {
            with(|app| {
                *app.search.borrow_mut() = text.trim().to_lowercase();
                app.show(false);
            })
        });
        window.on_show_running(|on| {
            with(|app| {
                app.window.set_only_running(on);
                app.show(false);
            })
        });
        window.on_refresh(|| with(|app| app.load(true)));
        window.on_close_note(|| with(|app| app.window.set_note(Note::None)));
        window.on_show_logs(|name| {
            if let Err(error) = desktop::spawn(&["rde-logs", "--program", name.as_str()]) {
                log!("rde-logs: {error}");
            }
        });
        window.on_act(|name, action| with(|app| app.ask(&name, &action)));
        window.on_answered(|yes| {
            with(|app| {
                app.window.set_question_name("".into());
                let question = app.question.take();
                if let (true, Some((name, action))) = (yes, question) {
                    app.act(name, action);
                }
            })
        });
    }

    fn load(&self, again: bool) {
        *self.services.borrow_mut() = rde_services::all();
        self.show(again);
    }

    /// `again` also puts back a switch that was moved without success.
    fn show(&self, again: bool) {
        let search = self.search.borrow();
        let running = self.window.get_only_running();
        let services = self.services.borrow();
        let rows: Vec<ServiceRow> = services
            .iter()
            .filter(|service| !running || service.runs())
            .filter(|service| {
                service.name.to_lowercase().contains(search.as_str())
                    || service.description.to_lowercase().contains(search.as_str())
            })
            .map(row)
            .collect();
        if again || *self.shown.borrow() != rows {
            self.window.set_rows(ModelRc::new(VecModel::from(rows.clone())));
            *self.shown.borrow_mut() = rows;
        }
    }

    fn ask(&self, name: &str, action: &str) {
        if self.busy.get() || name.is_empty() {
            return;
        }
        if action == "stop" || action == "restart" {
            // Saves the password for something that would be refused.
            if self.services.borrow().iter().any(|s| s.name == name && s.needed) {
                return self.window.set_note(Note::Needed);
            }
            let others = rde_services::also_stops(name);
            let network = NETWORK.contains(&name);
            if !others.is_empty() || network {
                let others: Vec<String> = others.into_iter().map(|s| s.name).collect();
                self.window.set_question_others(others.join(", ").into());
                self.window.set_question_network(network);
                self.window.set_question_action(action.into());
                self.window.set_question_name(name.into());
                *self.question.borrow_mut() = Some((name.into(), action.into()));
                return;
            }
        }
        self.act(name.into(), action.into());
    }

    fn act(&self, name: String, action: String) {
        self.busy.set(true);
        self.window.set_note(Note::None);
        self.window.set_working(name.as_str().into());
        std::thread::spawn(move || {
            let outcome = rde_services::call(&["change", &action, &name]);
            post(move |app| {
                app.busy.set(false);
                app.window.set_working("".into());
                app.window.set_note(match outcome {
                    Outcome::Done => Note::None,
                    Outcome::Cancelled => Note::Cancelled,
                    Outcome::Refused(Refusal::Needed) => Note::Needed,
                    Outcome::Refused(Refusal::KnownPassword) => Note::KnownPassword,
                    Outcome::Refused(Refusal::Unknown | Refusal::NotInstalled) => Note::Gone,
                    Outcome::Failed(reason) => {
                        app.window.set_detail(reason.into());
                        Note::Failed
                    }
                });
                app.load(true);
            });
        });
    }
}
