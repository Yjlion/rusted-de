//! Login screen: a normal window that `cage` shows full screen, talking to greetd.

mod choices;
mod ipc;
mod window;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("rde-greeter {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    match window::run() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            rde_common::log!("{error}");
            std::process::exit(1);
        }
    }
}
