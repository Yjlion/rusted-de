use crate::pam::{self, Question, Verdict};
use rde_common::config::{self, Config, parse_color};
use rde_common::{apply_theme, desktop, labwc, log, time};
use rde_keys::Layout;
use rde_layer::{Lock, LockEvent};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::error::Error;
use std::ffi::{CStr, CString};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

slint::include_modules!();

const SERVICE: &CStr = c"rde-lock";

struct App {
    window: LockWindow,
    lock: RefCell<Option<Lock>>,
    config: Config,
    answers: Sender<String>,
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

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

pub fn run() -> ExitCode {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let person = person(&passwd, rustix::process::getuid().as_raw());
    // Better an open screen than one that nobody can open again.
    let Some((login, name)) = person.and_then(|(l, n)| Some((CString::new(l).ok()?, n))) else {
        return ExitCode::from(crate::NO_USER as u8);
    };
    if let Err(error) = rde_layer::init() {
        log!("{error}");
        return ExitCode::from(crate::NO_DISPLAY as u8);
    }
    match show(login, &name) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn show(login: CString, name: &str) -> Result<(), Box<dyn Error>> {
    let config = Config::load();
    let color = parse_color(&config.appearance.background).unwrap_or([47, 69, 80]);
    let (window, lock) = rde_layer::lock(
        color,
        |event| match event {
            LockEvent::Locked => crate::say_locked(),
            LockEvent::Refused => std::process::exit(crate::REFUSED),
        },
        LockWindow::new,
    )?;
    apply_theme!(&window, Theme, &config);
    window.set_backdrop(slint::Color::from_rgb_u8(color[0], color[1], color[2]));
    window.set_name(name.into());
    let (answers, receiver) = channel();
    let app = Rc::new(App { window, lock: RefCell::new(Some(lock)), config, answers });
    APP.set(Some(app.clone()));
    app.connect();
    app.show_time();
    app.show_layout();
    time::every_minute(|| post(App::show_time));
    // The panel changes the layout, and with it this file.
    config::watch(labwc::dir(), "environment", || post(App::show_layout));
    std::thread::spawn(move || ask(&login, &receiver));
    slint::run_event_loop_until_quit()?;
    // Only a verdict ends the loop, but nobody gets in because of a mistake about that.
    if app.window.get_status() != Status::Open {
        return Err("the window was closed without a password".into());
    }
    let lock = app.lock.borrow_mut().take();
    lock.map_or(Ok(()), Lock::unlock)
}

/// Asks until the answers are right.
fn ask(login: &CStr, answers: &Receiver<String>) {
    loop {
        let verdict = pam::check(SERVICE, login, &mut |question| {
            let (text, secret) = match question {
                Question::Secret(text) => (text, true),
                Question::Visible(text) => (text, false),
                Question::Note(text) => {
                    post(move |app| app.window.set_note(text.trim().into()));
                    return None;
                }
            };
            post(move |app| app.prompt(&text, secret));
            answers.recv().ok()
        });
        match verdict {
            Verdict::Right => {
                post(|app| {
                    app.window.set_status(Status::Open);
                    let _ = slint::quit_event_loop();
                });
                return;
            }
            Verdict::Wrong => post(|app| app.window.set_wrong(true)),
            Verdict::Broken => {
                log!("PAM does not ask for a password");
                post(|app| app.window.set_status(Status::Failed));
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_answer(|text| {
            with(|app| {
                app.window.set_status(Status::Checking);
                app.window.set_note("".into());
                let _ = app.answers.send(text.into());
            })
        });
        window.on_key_typed(|text| {
            with(|app| {
                let text = SharedString::from(rde_keys::typed(&text));
                let window = app.window.window();
                window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                window.dispatch_event(WindowEvent::KeyReleased { text });
            })
        });
        window.on_keyboard_toggled(|| with(App::fill_keys));
        window.on_next_layout(|| {
            if let Err(error) = desktop::spawn(&["rde-panel", "next-layout"]) {
                log!("rde-panel: {error}");
            }
        });
        window.on_sleep(|| {
            if let Err(error) = desktop::spawn(&["loginctl", "suspend"]) {
                log!("suspend: {error}");
            }
        });
    }

    fn prompt(&self, text: &str, secret: bool) {
        let window = &self.window;
        // PAM asks in English; the usual question is shown translated.
        let text = text.trim();
        let usual = secret && text.trim_end_matches(':').eq_ignore_ascii_case("password");
        window.set_prompt(if usual { "".into() } else { text.into() });
        window.set_secret(secret);
        window.set_status(Status::Asking);
        window.invoke_reset();
    }

    fn show_time(&self) {
        time::follow_zone();
        let now = time::now();
        self.window.set_time(now.clock(self.config.panel.clock_24h).into());
        self.window.set_date(now.date().into());
    }

    fn show_layout(&self) {
        let layout = labwc::current_layout(&self.config);
        self.window.set_layout(labwc::layout_label(&self.config, layout).into());
        self.window.set_keys(ModelRc::default());
        self.fill_keys();
    }

    /// The keys are worked out only once somebody wants to see them.
    fn fill_keys(&self) {
        let window = &self.window;
        if !window.get_keyboard() || window.get_keys().row_count() > 0 {
            return;
        }
        let layout = self.config.input.layouts.get(labwc::current_layout(&self.config));
        let layout = layout.and_then(|l| Layout::new(l)).or_else(|| Layout::new("us"));
        let Some(layout) = layout else {
            log!("no keyboard layout for the screen");
            return;
        };
        window.set_keys(model(layout.rows.iter().map(|row| {
            model(row.iter().map(|key| KeyCap {
                code: key.code as i32,
                labels: model(key.labels.iter().map(|l| rde_keys::shown(l).into())),
            }))
        })));
    }
}

/// Login and full name of the person with this number.
fn person(passwd: &str, uid: u32) -> Option<(String, String)> {
    passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        let [login, _, number, _, gecos, ..] = fields[..] else { return None };
        if number.parse() != Ok(uid) {
            return None;
        }
        let name = gecos.split(',').next().unwrap_or_default().trim();
        // Alpine writes this when no name was given.
        let name = if name.is_empty() || name == "Linux User" { login } else { name };
        Some((login.into(), name.into()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_is_it() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nann:x:1000:1000:Ann Lee,,,:/home/ann:/bin/sh\n\
                      bob:x:1001:1001:Linux User:/home/bob:/bin/ash\nbroken:x\n";
        assert_eq!(person(passwd, 1000), Some(("ann".into(), "Ann Lee".into())));
        assert_eq!(person(passwd, 1001), Some(("bob".into(), "bob".into())));
        assert_eq!(person(passwd, 1002), None);
    }
}
