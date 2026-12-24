//! Settings. Writes the configuration file; the other programs notice the change
//! themselves. System-wide changes go through `rde-admin`, `rde-users` and polkit.

mod displays;
mod keyboards;
mod network;
mod sound;
mod system;
mod window;

const USAGE: &str = "Usage: rde-settings [PAGE]
Pages: appearance panel language keyboard display sound network bluetooth proxy remote time power programs users about";

fn main() {
    rde_common::desktop::hide_session_bus();
    let argument = std::env::args().nth(1).unwrap_or_default();
    if argument == "--version" {
        println!("rde-settings {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let Some(page) = window::page(&argument) else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    if let Err(error) = window::run(page) {
        rde_common::log!("{error}");
        std::process::exit(1);
    }
}
