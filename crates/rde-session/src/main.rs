//! Starts everything that belongs to a login and sleeps until it ends.
//!
//!   rde-session            the desktop; run by the login screen
//!   rde-session --greeter  the login screen; run by greetd

mod children;
mod desktop;
mod greeter;

use rde_common::Config;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        None => desktop::enter_bus(),
        Some("--on-bus") => desktop::run(),
        Some("--greeter") => greeter::run(),
        Some("--version") => {
            println!("rde-session {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(_) => {
            eprintln!("Usage: rde-session [--greeter]");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            rde_common::log!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Drawing with the CPU works on every machine; the graphics card is opt-in.
fn choose_renderer(config: &Config, command: &mut Command) {
    if std::env::var_os("WLR_RENDERER").is_none() && !config.display.gpu {
        command.env("WLR_RENDERER", "pixman");
    }
}
