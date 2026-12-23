//! File manager.

mod drives;
mod folder;
mod icons;
mod listing;
mod ops;
mod shelf;
mod thumbnails;
mod trash;
mod window;

const USAGE: &str = "Usage: rde-files [FOLDER or FILE]";

fn main() {
    rde_common::desktop::hide_session_bus();
    let argument = std::env::args_os().nth(1);
    match argument.as_ref().and_then(|a| a.to_str()) {
        Some("--version") => println!("rde-files {}", env!("CARGO_PKG_VERSION")),
        Some(option) if option.starts_with("--") => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
        _ => {
            if let Err(error) = window::run(argument) {
                rde_common::log!("{error}");
                std::process::exit(1);
            }
        }
    }
}

/// A fresh, empty directory for one test.
#[cfg(test)]
fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rde-files-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
