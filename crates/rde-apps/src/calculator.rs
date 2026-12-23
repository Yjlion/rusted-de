//! Calculator.

use crate::sum::{self, Wrong};
use crate::{CalculatorWindow, Past, common, themed};
use rde_common::config::Config;
use slint::{ComponentHandle, Model, VecModel};
use std::cell::Cell;
use std::error::Error;
use std::ffi::OsString;
use std::rc::Rc;

const HISTORY: usize = 50;

thread_local! {
    static WINDOW: std::cell::RefCell<Option<slint::Weak<CalculatorWindow>>> =
        const { std::cell::RefCell::new(None) };
}

pub fn run(_: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let window = CalculatorWindow::new()?;
    slint::set_xdg_app_id("rde-calculator")?;
    themed!(&window, &Config::load());
    WINDOW.set(Some(window.as_weak()));
    let past = Rc::new(VecModel::<Past>::default());
    window.set_past(past.clone().into());
    let memory = Rc::new(Cell::new(0.0));

    window.on_type({
        let window = window.as_weak();
        move |text| common::type_into(&window, text)
    });
    window.on_edited({
        let window = window.as_weak();
        move |text| {
            if let Some(window) = window.upgrade() {
                // Only a preview: half a calculation is no mistake.
                let result = sum::evaluate(&text).map(sum::format).unwrap_or_default();
                window.set_result(result.into());
                window.set_undefined(false);
                window.set_wrong(false);
            }
        }
    });
    window.on_equals({
        let window = window.as_weak();
        move |text| {
            let Some(window) = window.upgrade() else { return };
            match sum::evaluate(&text) {
                Ok(value) => {
                    let result = sum::format(value);
                    if past.row_count() >= HISTORY {
                        past.remove(past.row_count() - 1);
                    }
                    past.insert(0, Past { sum: text, result: result.as_str().into() });
                    window.set_result("".into());
                    window.invoke_put(result.into());
                }
                Err(wrong) => {
                    window.set_undefined(wrong == Wrong::Undefined);
                    window.set_wrong(wrong != Wrong::Undefined);
                }
            }
        }
    });
    window.on_memory({
        let window = window.as_weak();
        move |action, text| {
            let Some(window) = window.upgrade() else { return };
            match action.as_str() {
                "clear" => memory.set(0.0),
                "recall" => window.invoke_insert(sum::format(memory.get()).into()),
                _ => {
                    if let Ok(value) = sum::evaluate(&text) {
                        memory.set(memory.get() + value);
                    }
                }
            }
            window.set_remembered(memory.get() != 0.0);
        }
    });
    common::on_settings(|config| {
        if let Some(window) = WINDOW.with_borrow(|w| w.as_ref().and_then(|w| w.upgrade())) {
            themed!(&window, &config);
        }
    });
    Ok(window.run()?)
}
