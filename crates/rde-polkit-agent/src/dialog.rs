//! The password dialog, run as a separate short-lived process.

use crate::helper::{Helper, Line};
use rde_common::{Config, apply_theme, log};
use rde_layer::{Anchor, KeyboardInteractivity, Layer, LayerOptions};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};
use std::cell::RefCell;
use std::error::Error;
use std::io::Read;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

slint::include_modules!();

const ATTEMPTS: u32 = 3;

#[derive(Debug, Default, PartialEq)]
pub struct Request {
    pub message: String,
    pub command: String,
    pub cookie: String,
    pub users: Vec<String>,
}

impl Request {
    /// NUL separated; none of the fields can contain one.
    pub fn encode(&self) -> String {
        let clean = |s: &str| s.replace('\0', "");
        let mut fields = vec![clean(&self.message), clean(&self.command), clean(&self.cookie)];
        fields.extend(self.users.iter().map(|u| clean(u)));
        fields.join("\0")
    }

    fn decode(text: &str) -> Option<Self> {
        let mut fields = text.split('\0').map(String::from);
        let request = Self {
            message: fields.next()?,
            command: fields.next()?,
            cookie: fields.next()?,
            users: fields.collect(),
        };
        (!request.users.is_empty()).then_some(request)
    }
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let request = Request::decode(&input).ok_or("incomplete request")?;

    rde_layer::init()?;
    // Dims the desktop, so it is clear that everything waits for this answer.
    let everywhere = LayerOptions {
        namespace: "rde-polkit-shade",
        layer: Layer::Overlay,
        anchor: Anchor::all(),
        exclusive_zone: -1,
        ..Default::default()
    };
    let _shade = rde_layer::solid(everywhere, [0, 0, 0, 130], |_| {});
    let options = LayerOptions {
        namespace: "rde-polkit",
        layer: Layer::Overlay,
        fit_content: true,
        // No other program can read the keyboard while this is open.
        keyboard: KeyboardInteractivity::Exclusive,
        ..Default::default()
    };
    let dialog = rde_layer::create(options, Dialog::new)?;
    apply_theme!(&dialog, Theme, &Config::load());
    dialog.set_message(request.message.as_str().into());
    dialog.set_command(request.command.as_str().into());
    let users: Vec<SharedString> = request.users.iter().map(Into::into).collect();
    dialog.set_users(ModelRc::new(VecModel::from(users)));

    // Dropping the sender ends the conversation that waits for it.
    let answers: Rc<RefCell<Sender<String>>> =
        Rc::new(RefCell::new(converse(&dialog, &request, 0)));
    dialog.on_answer({
        let (answers, weak) = (answers.clone(), dialog.as_weak());
        move |text| {
            weak.unwrap().set_status(Status::Checking);
            let _ = answers.borrow().send(text.into());
        }
    });
    let request = Rc::new(request);
    dialog.on_pick_user({
        let weak = dialog.as_weak();
        move |index| {
            let dialog = weak.unwrap();
            dialog.set_status(Status::Asking);
            *answers.borrow_mut() = converse(&dialog, &request, index as usize);
            dialog.invoke_reset();
        }
    });
    dialog.on_cancel(|| std::process::exit(1));
    dialog.show()?;
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// Lets the helper ask its questions, up to `ATTEMPTS` times, on its own thread.
fn converse(dialog: &Dialog, request: &Request, user: usize) -> Sender<String> {
    let (sender, answers) = channel();
    let (user, cookie) = (request.users[user].clone(), request.cookie.clone());
    let weak = dialog.as_weak();
    std::thread::spawn(move || attempt(&user, &cookie, &weak, &answers));
    sender
}

fn attempt(user: &str, cookie: &str, weak: &Weak<Dialog>, answers: &Receiver<String>) {
    for left in (0..ATTEMPTS).rev() {
        let helper = match Helper::start(user, cookie) {
            Ok(helper) => helper,
            Err(error) => {
                log!("polkit helper: {error}");
                let _ = weak.upgrade_in_event_loop(|d| d.set_status(Status::Failed));
                return;
            }
        };
        let mut switched_user = false;
        let success = helper.converse(|line| match line {
            Line::Prompt { text, visible } => {
                // Our own translated label is clearer than PAM's "Password:".
                let plain = text.trim_end_matches(':').eq_ignore_ascii_case("password");
                let text = if plain { String::new() } else { text.clone() };
                let visible = *visible;
                let _ = weak.upgrade_in_event_loop(move |d| {
                    d.set_prompt(text.into());
                    d.set_visible_input(visible);
                });
                let answer = answers.recv().ok();
                switched_user = answer.is_none();
                answer
            }
            Line::Info(text) => {
                let text = SharedString::from(text);
                let _ = weak.upgrade_in_event_loop(move |d| d.set_info(text));
                None
            }
            _ => None,
        });
        if switched_user {
            return;
        }
        if success {
            std::process::exit(0);
        }
        if left > 0 {
            let _ = weak.upgrade_in_event_loop(|d| {
                d.set_status(Status::Wrong);
                d.invoke_reset();
            });
        }
    }
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_encoding() {
        let request = Request {
            message: "Line one\nline two".into(),
            command: String::new(),
            cookie: "3-abc".into(),
            users: vec!["anna".into(), "root".into()],
        };
        assert_eq!(Request::decode(&request.encode()), Some(request));
        assert_eq!(Request::decode("a\0b\0c"), None);
    }
}
