//! The panel. Everything except the bar is created when opened and freed when closed.

mod apps;
mod inhibit;
mod login1;
mod notify;
mod system;
mod ui;

const COMMANDS: &[&str] = &[
    "menu",
    "calendar",
    "next-layout",
    "volume-up",
    "volume-down",
    "volume-mute",
    "brightness-up",
    "brightness-down",
    "quit",
];

fn main() {
    let argument = std::env::args().nth(1);
    let result = match argument.as_deref() {
        None => ui::run(),
        Some("--version") => {
            println!("rde-panel {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(command) if COMMANDS.contains(&command) => notify::call(command).map_err(Into::into),
        Some(_) => {
            eprintln!("Usage: rde-panel [{}]", COMMANDS.join("|"));
            std::process::exit(2);
        }
    };
    if let Err(error) = result {
        rde_common::log!("{error}");
        std::process::exit(1);
    }
}
