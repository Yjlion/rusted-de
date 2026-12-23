use crate::choices::{self, Session, User};
use crate::ipc::{ErrorType, Greetd, MessageType, Request, Response};
use rde_common::config::parse_color;
use rde_common::greeter::{CHANGED_LAYOUT, State};
use rde_common::{Config, apply_theme, locale, log, time};
use rde_keys::Layout;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::io;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

slint::include_modules!();

/// To the thread that waits for greetd; PAM delays answers after a wrong password.
enum Step {
    Begin(String),
    Answer(String),
    Start { command: Vec<String>, environment: Vec<String> },
}

enum Event {
    Prompt {
        secret: bool,
        text: String,
    },
    /// Text from PAM that needs no answer.
    Note {
        text: String,
    },
    Accepted,
    Wrong,
    Broken(String),
    Started,
}

struct App {
    window: GreeterWindow,
    config: RefCell<Config>,
    state: RefCell<State>,
    users: Vec<User>,
    sessions: Vec<Session>,
    steps: Sender<Step>,
    exit_code: Cell<i32>,
    clock: Timer,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

fn strings<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> ModelRc<SharedString> {
    model(items.into_iter().map(|s| SharedString::from(s.as_ref())))
}

pub fn run() -> Result<i32, Box<dyn Error>> {
    let greetd = Greetd::connect()?;
    let mut config = Config::load();
    let state = State::load();
    if let Some(language) = &state.language {
        config.language = language.clone();
    }
    let window = GreeterWindow::new()?;
    let (steps, receiver) = channel();
    std::thread::spawn(move || talk(greetd, receiver));
    let app = Rc::new(App {
        window,
        users: choices::users(),
        sessions: choices::sessions(locale::current(&config)),
        config: RefCell::new(config),
        state: RefCell::new(state),
        steps,
        exit_code: Cell::new(0),
        clock: Timer::default(),
    });
    APP.set(Some(app.clone()));
    app.connect();
    app.fill();
    app.show_time();
    app.window.window().set_fullscreen(true);
    app.window.show()?;
    app.pick_user(app.window.get_user());
    slint::run_event_loop()?;
    Ok(app.exit_code.get())
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_pick_user(|index| with(|app| app.pick_user(index)));
        window.on_name_entered(|name| with(|app| app.begin(name.trim())));
        window.on_answer(|text| {
            with(|app| {
                app.window.set_status(Status::Checking);
                let _ = app.steps.send(Step::Answer(text.into()));
            })
        });
        window.on_pick_language(|index| {
            with(|app| {
                let code = locale::LANGUAGES[index as usize].code;
                app.state.borrow_mut().language = Some(code.into());
                app.config.borrow_mut().language = code.into();
                app.save();
                app.fill();
            })
        });
        window.on_pick_layout(|index| {
            with(|app| {
                let layout = app.config.borrow().input.layouts.get(index as usize).cloned();
                app.state.borrow_mut().layout = layout;
                app.save();
                app.exit_code.set(CHANGED_LAYOUT);
                let _ = slint::quit_event_loop();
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
        window.on_keyboard_toggled(|| {
            with(|app| {
                app.state.borrow_mut().keyboard = app.window.get_keyboard();
                app.save();
                app.fill_keys();
            })
        });
        window.on_power(|action| {
            if let Err(error) = Command::new("loginctl").arg(action.as_str()).spawn() {
                log!("{action}: {error}");
            }
        });
    }

    fn save(&self) {
        if let Err(error) = self.state.borrow().save() {
            log!("cannot remember the choice: {error}");
        }
    }

    fn fill(&self) {
        let (config, state) = (self.config.borrow(), self.state.borrow());
        let window = &self.window;
        apply_theme!(window, Theme, &config);
        if let Some([r, g, b]) = parse_color(&config.appearance.background) {
            window.set_backdrop(slint::Color::from_rgb_u8(r, g, b));
        }
        window.set_users(strings(self.users.iter().map(|u| &u.name)));
        let user = self.users.iter().position(|u| Some(&u.login) == state.user.as_ref());
        // The entry after the last one stands for typing a name.
        window.set_user(user.unwrap_or(0) as i32);
        window.set_sessions(strings(self.sessions.iter().map(|s| &s.name)));
        let session = self.sessions.iter().position(|s| Some(&s.id) == state.session.as_ref());
        window.set_session(session.unwrap_or(0) as i32);
        window.set_languages(strings(locale::LANGUAGES.iter().map(|l| {
            // The Asian names need a font that is not always there.
            if ["zh_CN", "ja"].contains(&l.code) {
                format!("{} ({})", l.name, l.english)
            } else {
                l.name.into()
            }
        })));
        let language = locale::current(&config).code;
        let language = locale::LANGUAGES.iter().position(|l| l.code == language);
        window.set_language(language.unwrap_or(0) as i32);
        let layouts = &config.input.layouts;
        window.set_layouts(strings(layouts.iter().map(|l| l.to_uppercase())));
        let layout = layouts.iter().position(|l| Some(l) == state.layout.as_ref());
        window.set_layout(layout.unwrap_or(0) as i32);
        window.set_keyboard(state.keyboard);
        self.fill_keys();
    }

    /// The keys are worked out only once somebody wants to see them.
    fn fill_keys(&self) {
        let window = &self.window;
        if !window.get_keyboard() || window.get_keys().row_count() > 0 {
            return;
        }
        let config = self.config.borrow();
        let layout = config.input.layouts.get(window.get_layout() as usize);
        let layout = layout.and_then(|l| Layout::new(l)).or_else(|| Layout::new("us"));
        let Some(layout) = layout else {
            log!("no keyboard layout for the screen");
            return;
        };
        window.set_keys(model(layout.rows.iter().map(|row| {
            model(row.iter().map(|key| KeyCap {
                code: key.code as i32,
                labels: strings(key.labels.iter().map(|l| rde_keys::shown(l))),
            }))
        })));
    }

    /// Wakes up once a minute.
    fn show_time(&self) {
        let now = time::now();
        self.window.set_time(now.clock(self.config.borrow().panel.clock_24h).into());
        self.window.set_date(now.date().into());
        let wait = Duration::from_secs(u64::from(60 - now.second.min(59)));
        self.clock.start(TimerMode::SingleShot, wait, || with(App::show_time));
    }

    fn pick_user(&self, index: i32) {
        match self.users.get(index as usize) {
            Some(user) => self.begin(&user.login),
            None => {
                self.window.set_status(Status::Name);
                self.window.invoke_reset();
            }
        }
    }

    fn begin(&self, login: &str) {
        if login.is_empty() {
            return;
        }
        self.state.borrow_mut().user = Some(login.into());
        self.window.set_note("".into());
        self.window.set_status(Status::Checking);
        let _ = self.steps.send(Step::Begin(login.into()));
    }

    fn event(&self, event: Event) {
        let window = &self.window;
        match event {
            Event::Prompt { secret, text } => {
                // PAM asks in English; the usual question is shown translated.
                let usual =
                    secret && text.trim().trim_end_matches(':').eq_ignore_ascii_case("password");
                window.set_prompt(if usual { "".into() } else { text.trim().into() });
                window.set_secret(secret);
                window.set_status(Status::Asking);
                window.invoke_reset();
            }
            Event::Note { text } => window.set_note(text.trim().into()),
            Event::Accepted => self.start(),
            Event::Wrong => {
                window.set_wrong(true);
                // A new attempt starts at once, so typing can go on.
                let user = self.state.borrow().user.clone();
                match user.filter(|_| !self.typed_name()) {
                    Some(user) => self.begin(&user),
                    None => self.pick_user(self.users.len() as i32),
                }
            }
            Event::Broken(error) => {
                log!("greetd: {error}");
                window.set_note(error.into());
                window.set_status(Status::Failed);
            }
            Event::Started => {
                self.save();
                let _ = slint::quit_event_loop();
            }
        }
    }

    fn typed_name(&self) -> bool {
        self.window.get_user() as usize >= self.users.len()
    }

    fn start(&self) {
        let Some(session) = self.sessions.get(self.window.get_session() as usize) else {
            self.event(Event::Broken("/usr/share/wayland-sessions is empty".into()));
            return;
        };
        self.state.borrow_mut().session = Some(session.id.clone());
        let language = locale::current(&self.config.borrow()).posix;
        let _ = self.steps.send(Step::Start {
            command: session.command.clone(),
            environment: vec![format!("LANG={language}"), "XDG_SESSION_TYPE=wayland".into()],
        });
    }
}

fn talk(mut greetd: Greetd, steps: Receiver<Step>) {
    let post = |event| {
        let _ = slint::invoke_from_event_loop(move || with(|app| app.event(event)));
    };
    // Whether greetd holds an unfinished login that has to be cancelled first.
    let mut open = false;
    for step in steps {
        let result = match step {
            Step::Begin(username) => {
                if open {
                    let _ = greetd.ask(&Request::CancelSession);
                }
                open = true;
                greetd.ask(&Request::CreateSession { username: &username })
            }
            Step::Answer(mut text) => {
                let result =
                    greetd.ask(&Request::PostAuthMessageResponse { response: Some(&text) });
                overwrite(&mut text);
                result
            }
            Step::Start { command, environment } => {
                let request = Request::StartSession { cmd: &command, env: &environment };
                match greetd.ask(&request) {
                    Ok(Response::Success) => post(Event::Started),
                    Ok(Response::Error { description, .. }) => post(Event::Broken(description)),
                    Ok(other) => post(Event::Broken(format!("{other:?}"))),
                    Err(error) => post(Event::Broken(error.to_string())),
                }
                continue;
            }
        };
        open &= !advance(&mut greetd, result, &post);
    }
}

/// Goes on until greetd needs the user. Returns whether the login is over.
fn advance(greetd: &mut Greetd, mut result: io::Result<Response>, post: &impl Fn(Event)) -> bool {
    loop {
        match result {
            Ok(Response::Success) => {
                post(Event::Accepted);
                return false;
            }
            Ok(Response::AuthMessage { auth_message_type: kind, auth_message: text }) => {
                match kind {
                    MessageType::Visible | MessageType::Secret => {
                        post(Event::Prompt { secret: kind == MessageType::Secret, text });
                        return false;
                    }
                    MessageType::Info | MessageType::Error => post(Event::Note { text }),
                }
                result = greetd.ask(&Request::PostAuthMessageResponse { response: None });
            }
            Ok(Response::Error { error_type, description }) => {
                let _ = greetd.ask(&Request::CancelSession);
                post(match error_type {
                    ErrorType::AuthError => Event::Wrong,
                    ErrorType::Error => Event::Broken(description),
                });
                return true;
            }
            Err(error) => {
                post(Event::Broken(error.to_string()));
                return true;
            }
        }
    }
}

fn overwrite(secret: &mut String) {
    let mut bytes = std::mem::take(secret).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}
