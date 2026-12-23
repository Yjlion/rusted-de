//! Locks the screen. `rde-panel` starts it before the computer sleeps, when nobody has used
//! it for a while, and on Super+L.
//!
//! Two processes, only while the screen is locked: one shows the window, the other starts it
//! again if it should ever crash. The compositor keeps the session hidden in between.

mod pam;
mod window;

use rde_common::log;
use rustix::fs::{FlockOperation, flock};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

/// Printed as soon as nothing of the session can be seen any more.
const LOCKED: &str = "locked";
/// Exit codes of the window after which starting it again would be of no use.
const REFUSED: i32 = 3;
const NO_DISPLAY: i32 = 4;
const NO_USER: i32 = 5;

fn main() -> ExitCode {
    let argument = std::env::args().nth(1);
    match argument.as_deref() {
        None => match guard() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                log!("{error}");
                ExitCode::FAILURE
            }
        },
        Some("--window") => window::run(),
        Some("--version") => {
            println!("rde-lock {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some(_) => {
            eprintln!("Usage: rde-lock");
            ExitCode::from(2)
        }
    }
}

/// Whoever wanted to know may be gone, which is no reason to stop.
fn say_locked() {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{LOCKED}").and_then(|()| out.flush());
}

/// Held as long as the screen is locked. `None` if it is already.
fn only_one() -> io::Result<Option<File>> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let dir = dir.ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    let file =
        File::options().write(true).create(true).truncate(false).open(dir.join("rde-lock"))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Shows the window until it ends and returns its exit code, `None` after a signal.
fn show(locked: &mut bool) -> io::Result<Option<i32>> {
    let mut window = Command::new("/proc/self/exe")
        .arg("--window")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let lines = window.stdout.take().map(BufReader::new).into_iter().flat_map(BufRead::lines);
    for line in lines.map_while(Result::ok) {
        if line == LOCKED && !std::mem::replace(locked, true) {
            say_locked();
        }
    }
    Ok(window.wait()?.code())
}

fn guard() -> io::Result<()> {
    let Some(_only) = only_one()? else {
        say_locked();
        return Ok(());
    };
    let (mut locked, mut crashes) = (false, 0);
    loop {
        let started = Instant::now();
        match show(&mut locked) {
            Ok(Some(0)) => return Ok(()),
            // The session is over.
            Ok(Some(NO_DISPLAY)) => {
                return Err(io::Error::other("the compositor cannot be reached"));
            }
            Ok(Some(REFUSED)) if !locked => {
                return Err(io::Error::other("something else has locked the screen"));
            }
            Ok(Some(NO_USER)) if !locked => {
                return Err(io::Error::other("nobody could unlock the screen again"));
            }
            Ok(code) => log!("the window has ended ({code:?})"),
            Err(error) => log!("the window does not start: {error}"),
        }
        crashes = if started.elapsed() < Duration::from_secs(5) { crashes + 1 } else { 1 };
        // A locked screen needs its window back, however often it takes.
        if !locked && crashes >= 3 {
            return Err(io::Error::other("the window cannot be shown"));
        }
        std::thread::sleep(Duration::from_millis(200) * crashes.min(10));
    }
}
