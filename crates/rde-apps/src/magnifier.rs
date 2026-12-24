//! Switches the lens of the compositor. The bar is all there is here: the compositor
//! draws the lens, and presses of keys that no keyboard has tell it what to do.

use crate::{MagnifierWindow, common, themed};
use rde_common::config::{Config, Magnifier};
use rde_common::{labwc, log};
use rde_layer::{Anchor, Layer, LayerOptions, VirtualKeyboard};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::rc::Rc;

/// Width and height of the lens for the three choices.
const SIZES: [(u32, u32); 3] = [(320, 200), (480, 300), (760, 460)];

struct App {
    window: MagnifierWindow,
    keys: VirtualKeyboard,
    scale: Cell<f32>,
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
    let Some(_lock) = common::only_one("rde-magnifier")? else { return Ok(()) };
    rde_layer::init()?;
    let config = Config::load();
    let options = LayerOptions {
        namespace: "rde-magnifier",
        layer: Layer::Top,
        anchor: Anchor::TOP,
        fit_content: true,
        margin: (8, 0, 0, 0),
        ..Default::default()
    };
    let window = rde_layer::create(options, MagnifierWindow::new)?;
    let keys = rde_layer::virtual_keyboard().ok_or("the compositor accepts no keys")?;
    themed!(&window, &config);
    let app = Rc::new(App { window, keys, scale: Cell::new(config.magnifier.scale) });
    APP.set(Some(app.clone()));
    let window = &app.window;
    window.set_size(size_of(&config.magnifier));
    window.on_turn(|on| with(|app| app.show(on)));
    window.on_step(|by| {
        with(|app| {
            let wanted = app.scale.get() + by as f32 * Magnifier::STEP;
            app.scale.set(wanted.clamp(1.0 + Magnifier::STEP, Magnifier::LARGEST));
            app.show(true);
            save(|lens| lens.scale = app.scale.get());
        })
    });
    window.on_resize(|size| {
        let Some((width, height)) = SIZES.get(size as usize).copied() else { return };
        // The panel hands it on to the compositor.
        save(|lens| (lens.width, lens.height) = (width, height));
    });
    window.on_put_away(|| {
        let _ = slint::quit_event_loop();
    });
    common::on_settings(|config| {
        with(|app| {
            themed!(&app.window, &config);
            app.window.set_size(size_of(&config.magnifier));
        })
    });
    app.show(true);
    window.show()?;
    slint::run_event_loop_until_quit()?;
    Ok(())
}

fn save(change: impl FnOnce(&mut Magnifier)) {
    if let Err(error) = Config::update(|config| change(&mut config.magnifier)) {
        log!("cannot save the configuration: {error}");
    }
}

fn size_of(lens: &Magnifier) -> i32 {
    SIZES.iter().position(|size| *size == (lens.width, lens.height)).map_or(-1, |i| i as i32)
}

/// Whatever the lens did before: first off, then as large as wanted.
fn presses(scale: Option<f32>) -> Vec<&'static str> {
    let steps = |scale: f32| ((scale - 1.0) / Magnifier::STEP).round() as usize;
    // Super+= has no limit, so there is some room.
    let mut keys = vec![labwc::LENS_SMALLER; 2 * steps(Magnifier::LARGEST)];
    keys.extend(vec![labwc::LENS_LARGER; scale.map_or(0, steps)]);
    keys
}

impl App {
    fn show(&self, on: bool) {
        self.window.set_on(on);
        self.window.set_scale(self.scale.get());
        if let Err(error) = self.keys.press_symbols(&presses(on.then_some(self.scale.get()))) {
            log!("cannot reach the compositor: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_to_a_scale() {
        let larger =
            |scale| presses(scale).iter().filter(|key| **key == labwc::LENS_LARGER).count();
        assert_eq!((larger(None), larger(Some(1.5)), larger(Some(8.0))), (0, 1, 14));
        assert!(presses(Some(2.0)).starts_with(&[labwc::LENS_SMALLER; 28]));
    }
}
