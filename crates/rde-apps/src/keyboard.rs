//! On-screen keyboard for touch screens and broken keyboards.

use crate::{KeyCap, KeyboardWindow, common, themed};
use rde_common::config::Config;
use rde_common::{desktop, log};
use rde_keys::{Key, Layout};
use rde_layer::{Anchor, Layer, LayerOptions, Modifiers, VirtualKeyboard};
use rustix::fs::{FlockOperation, flock};
use rustix::process::{Pid, Signal, kill_process};
use slint::{ComponentHandle, ModelRc};
use std::cell::RefCell;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::PathBuf;
use std::rc::Rc;

struct App {
    window: KeyboardWindow,
    typing: VirtualKeyboard,
    layouts: RefCell<Vec<String>>,
    /// The layout in use, with its code.
    current: RefCell<Option<(String, Layout)>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(action: impl FnOnce(&App)) {
    if let Some(app) = APP.with_borrow(|app| app.clone()) {
        action(&app);
    }
}

pub fn run(_: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let Some(_lock) = only_one()? else { return Ok(()) };
    rde_layer::init()?;
    let config = Config::load();
    let height = config.appearance.font_size * 17;
    let options = LayerOptions {
        namespace: "rde-keyboard",
        layer: Layer::Top,
        anchor: Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        size: (0, height),
        exclusive_zone: height as i32,
        ..Default::default()
    };
    let window = rde_layer::create(options, KeyboardWindow::new)?;
    let typing = rde_layer::virtual_keyboard().ok_or("the compositor accepts no typing")?;
    themed!(&window, &config);
    let app = Rc::new(App {
        window,
        typing,
        layouts: RefCell::new(config.input.layouts),
        current: RefCell::default(),
    });
    APP.set(Some(app.clone()));
    app.use_layout(0);
    let window = &app.window;
    window.on_pressed(|code, _| with(|app| app.key(code as u32, true)));
    window.on_released(|code, _| with(|app| app.key(code as u32, false)));
    window.on_next_layout(|| {
        with(|app| {
            let layouts = app.layouts.borrow();
            let current = app.current.borrow().as_ref().map(|(code, _)| code.clone());
            let index = layouts.iter().position(|l| Some(l) == current.as_ref()).unwrap_or(0);
            let next = (index + 1) % layouts.len().max(1);
            drop(layouts);
            app.use_layout(next);
        })
    });
    window.on_menu(|| {
        if let Err(error) = desktop::spawn(&["rde-panel", "menu"]) {
            log!("cannot open the menu: {error}");
        }
    });
    window.on_put_away(|| {
        let _ = slint::quit_event_loop();
    });
    common::on_settings(|config| {
        with(|app| {
            themed!(&app.window, &config);
            if *app.layouts.borrow() != config.input.layouts {
                *app.layouts.borrow_mut() = config.input.layouts;
                app.use_layout(0);
            }
        })
    });
    window.show()?;
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// Starting the program again closes the keyboard.
fn only_one() -> Result<Option<File>, Box<dyn Error>> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let path = dir.ok_or("XDG_RUNTIME_DIR is not set")?.join("rde-keyboard.pid");
    let mut file =
        File::options().create(true).truncate(false).read(true).write(true).open(path)?;
    if flock(&file, FlockOperation::NonBlockingLockExclusive).is_ok() {
        file.set_len(0)?;
        file.rewind()?;
        write!(file, "{}", std::process::id())?;
        return Ok(Some(file));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    if let Some(pid) = text.trim().parse().ok().and_then(Pid::from_raw)
        // The number may be an old one that somebody else has now.
        && fs::read_to_string(format!("/proc/{}/cmdline", pid.as_raw_nonzero()))
            .is_ok_and(|line| line.contains("rde-"))
    {
        kill_process(pid, Signal::TERM)?;
    }
    Ok(None)
}

/// Rows of a layout as the window shows them.
pub fn caps(rows: &[Vec<Key>]) -> ModelRc<ModelRc<KeyCap>> {
    common::model(rows.iter().map(|row| {
        common::model(row.iter().map(|key| KeyCap {
            code: key.code as i32,
            labels: common::strings(key.labels.iter().map(|label| rde_keys::shown(label))),
        }))
    }))
}

impl App {
    fn use_layout(&self, index: usize) {
        let code = self.layouts.borrow().get(index).cloned().unwrap_or_else(|| "us".into());
        let Some(layout) = Layout::new(&code).or_else(|| Layout::new("us")) else {
            log!("no keyboard layout {code}");
            return;
        };
        if let Err(error) = self.typing.set_keymap(&layout.keymap()) {
            log!("cannot send the keyboard layout: {error}");
        }
        self.window.set_rows(caps(&layout.rows));
        let several = self.layouts.borrow().len() > 1;
        let name = code.split('(').next().unwrap_or_default().to_uppercase();
        self.window.set_layout_name(if several { name.into() } else { "".into() });
        *self.current.borrow_mut() = Some((code, layout));
    }

    fn key(&self, code: u32, pressed: bool) {
        let current = self.current.borrow();
        let Some((_, layout)) = &*current else { return };
        let masks = layout.masks;
        let window = &self.window;
        // With the evdev codes of the keys on the left, and of AltGr.
        let held = [
            (window.get_shift(), masks.shift, 42),
            (window.get_altgr(), masks.altgr, 100),
            (window.get_ctrl(), masks.ctrl, 29),
            (window.get_alt(), masks.alt, 56),
            (window.get_logo(), masks.logo, 125),
        ];
        let held = held.into_iter().filter(|(state, ..)| *state > 0);
        let depressed = held.clone().fold(0, |all, (_, mask, _)| all | mask);
        let locked = if window.get_caps() { masks.caps } else { 0 };
        // Some programs look at the state, others wait for the keys themselves.
        if pressed {
            held.for_each(|(_, _, code)| self.typing.key(code, true));
            self.typing.modifiers(Modifiers { depressed, locked });
            self.typing.key(code, true);
        } else {
            self.typing.key(code, false);
            held.for_each(|(_, _, code)| self.typing.key(code, false));
            self.typing.modifiers(Modifiers { depressed: 0, locked });
        }
    }
}
