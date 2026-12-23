//! Starts everything that belongs to a login and sleeps until it ends.
//!
//!   rde-session            the desktop; run by the login screen
//!   rde-session --greeter  the login screen; run by greetd
//!   rde-session --free-console  lets the first console show text again; run by rde-splash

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
        Some("--free-console") => free_console(),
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

/// A boot picture that crashed leaves the console in graphics mode. The kernel then refuses
/// to switch to another one, and greetd would wait for that for ever.
fn free_console() -> std::io::Result<()> {
    const KDSETMODE: rustix::ioctl::Opcode = 0x4b3a;
    const KD_TEXT: usize = 0;
    let console = std::fs::File::options().read(true).write(true).open("/dev/tty1")?;
    // SAFETY: this request takes a plain number and touches no memory of ours.
    unsafe {
        let request = rustix::ioctl::IntegerSetter::<KDSETMODE>::new_usize(KD_TEXT);
        Ok(rustix::ioctl::ioctl(console, request)?)
    }
}

/// Drawing with the CPU works on every machine; the graphics card is opt-in.
fn choose_renderer(config: &Config, command: &mut Command) {
    if std::env::var_os("WLR_RENDERER").is_none() && !config.display.gpu {
        command.env("WLR_RENDERER", "pixman");
    }
}
