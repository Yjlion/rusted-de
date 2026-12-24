//! Small programs in one file, because each would carry the same few megabytes of
//! toolkit. The name it is started with decides which one runs.

mod calculator;
mod characters;
#[path = "../../rde-ui/share/chooser.rs"]
mod chooser;
mod common;
mod editor;
mod keyboard;
mod logs;
mod magnifier;
mod screenshot;
mod services;
mod software;
mod sum;
mod viewer;

use std::error::Error;
use std::ffi::OsString;
use std::path::Path;

slint::include_modules!();

type Run = fn(Vec<OsString>) -> Result<(), Box<dyn Error>>;

const PROGRAMS: [(&str, Run); 10] = [
    ("rde-calculator", calculator::run),
    ("rde-characters", characters::run),
    ("rde-editor", editor::run),
    ("rde-keyboard", keyboard::run),
    ("rde-logs", logs::run),
    ("rde-magnifier", magnifier::run),
    ("rde-screenshot", screenshot::run),
    ("rde-services", services::run),
    ("rde-software", software::run),
    ("rde-viewer", viewer::run),
];

fn main() {
    rde_common::desktop::hide_session_bus();
    let mut arguments = std::env::args_os();
    let own = arguments.next().unwrap_or_default();
    let mut name = Path::new(&own).file_name().unwrap_or_default().to_owned();
    if name == "rde-apps" {
        name = arguments.next().unwrap_or_default();
    }
    let arguments: Vec<OsString> = arguments.collect();
    let Some((name, run)) = PROGRAMS.iter().find(|(program, _)| name == *program) else {
        let names = PROGRAMS.map(|(name, _)| name).join("|");
        eprintln!("Usage: rde-apps {names} [ARGUMENT]...");
        std::process::exit(2);
    };
    if arguments.first().is_some_and(|a| a == "--version") {
        println!("{name} {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Err(error) = run(arguments) {
        eprintln!("{name}: {error}");
        std::process::exit(1);
    }
}
