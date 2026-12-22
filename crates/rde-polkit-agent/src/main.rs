//! Polkit authentication agent for the login session.
//!
//! The agent itself never loads the GUI. For each request it runs a second copy
//! of this program that shows the dialog and exits, so the memory is only used
//! while a password prompt is visible.

mod agent;
mod dialog;
mod helper;

fn main() {
    let result = match std::env::args().nth(1).as_deref() {
        None => agent::run(),
        Some("--dialog") => dialog::run(),
        Some("--version") => {
            println!("rde-polkit-agent {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(_) => {
            eprintln!("Usage: rde-polkit-agent");
            std::process::exit(2);
        }
    };
    if let Err(error) = result {
        rde_common::log!("{error}");
        std::process::exit(1);
    }
}
