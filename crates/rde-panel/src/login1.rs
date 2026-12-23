//! What elogind does for a session: it says when the computer is about to sleep, and sets
//! the brightness of the screen, for which other programs would need root.

use rde_common::{Config, desktop, log};
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedFd;

const NAME: &str = "org.freedesktop.login1";

/// Sleeps until the computer wants to sleep, and locks the screen before it does.
pub fn watch_sleep() {
    let spawned = std::thread::Builder::new().stack_size(128 * 1024).spawn(|| {
        if let Err(error) = lock_before_sleep() {
            log!("the screen will not be locked before sleeping: {error}");
        }
    });
    if let Err(error) = spawned {
        log!("the screen will not be locked before sleeping: {error}");
    }
}

fn lock_before_sleep() -> zbus::Result<()> {
    let bus = Connection::system()?;
    let manager = manager(&bus)?;
    let signals = manager.receive_signal("PrepareForSleep")?;
    // As long as we hold this, elogind waits for us, but no longer than five seconds.
    let hold = || -> Option<OwnedFd> {
        let what = ("sleep", "rde-panel", "Locks the screen", "delay");
        let held = manager.call("Inhibit", &what);
        held.map_err(|error| log!("elogind will not wait for the lock: {error}")).ok()
    };
    let mut held = hold();
    for signal in signals {
        if signal.body().deserialize()? {
            if Config::load().power.lock
                && let Err(error) = lock_and_wait()
            {
                log!("rde-lock: {error}");
            }
            held = None;
        } else if held.is_none() {
            held = hold();
        }
    }
    Ok(())
}

/// Returns as soon as nothing of the session can be seen any more.
fn lock_and_wait() -> io::Result<()> {
    let mut locker = Command::new("rde-lock");
    locker.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut child = desktop::detach(&mut locker).spawn()?;
    let mut line = String::new();
    if let Some(out) = child.stdout.take() {
        BufReader::new(out).read_line(&mut line)?;
    }
    std::thread::Builder::new().stack_size(32 * 1024).spawn(move || child.wait())?;
    match line.trim() {
        "locked" => Ok(()),
        _ => Err(io::Error::other("the screen is not locked")),
    }
}

fn manager(bus: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(bus, NAME, "/org/freedesktop/login1", "org.freedesktop.login1.Manager")
}

/// Changes the brightness by one step and returns the new one, from 0 to 1. `None` if the
/// screen has none to change, as on most desktop computers.
pub fn step_brightness(up: bool) -> Option<f32> {
    let light = Backlight::find(Path::new("/sys/class/backlight"))?;
    let level = step(light.now, light.most, up);
    let set = || -> zbus::Result<()> {
        let bus = Connection::system()?;
        let session = Proxy::new(
            &bus,
            NAME,
            "/org/freedesktop/login1/session/auto",
            "org.freedesktop.login1.Session",
        )?;
        session.call("SetBrightness", &("backlight", light.name.as_str(), level))
    };
    if let Err(error) = set() {
        log!("cannot change the brightness: {error}");
        return Some(light.now as f32 / light.most as f32);
    }
    Some(level as f32 / light.most as f32)
}

struct Backlight {
    name: String,
    now: u32,
    most: u32,
}

impl Backlight {
    /// There may be several for the same screen; the kernel documents this order.
    fn find(dir: &Path) -> Option<Self> {
        let rank = |kind: &str| ["firmware", "platform", "raw"].iter().position(|k| *k == kind);
        let found = fs::read_dir(dir).ok()?.flatten().filter_map(|entry| {
            let read = |name: &str| fs::read_to_string(entry.path().join(name)).ok();
            let number = |name: &str| read(name)?.trim().parse::<u32>().ok();
            let most = number("max_brightness").filter(|most| *most > 0)?;
            let light = Self {
                name: entry.file_name().into_string().ok()?,
                now: number("brightness")?.min(most),
                most,
            };
            Some((rank(read("type")?.trim()), light))
        });
        found.min_by_key(|(rank, _)| rank.unwrap_or(usize::MAX)).map(|(_, light)| light)
    }
}

/// Steps of a tenth. Never quite dark: some screens would switch off.
fn step(now: u32, most: u32, up: bool) -> u32 {
    let tenth = (most / 10).max(1);
    let lowest = (most / 50).max(1);
    if up { now.saturating_add(tenth).min(most) } else { now.saturating_sub(tenth).max(lowest) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_steps() {
        assert_eq!(step(50, 100, true), 60);
        assert_eq!(step(95, 100, true), 100);
        assert_eq!(step(50, 100, false), 40);
        assert_eq!(step(5, 100, false), 2);
        // Old screens know few levels.
        assert_eq!(step(3, 7, true), 4);
        assert_eq!(step(1, 7, false), 1);
        assert_eq!(step(0, 7, true), 1);
    }

    #[test]
    fn best_backlight() {
        let dir = std::env::temp_dir().join(format!("rde-light-{}", std::process::id()));
        for (name, kind, now) in [("intel", "raw", "937"), ("acpi", "firmware", "7")] {
            let light = dir.join(name);
            fs::create_dir_all(&light).unwrap();
            fs::write(light.join("type"), format!("{kind}\n")).unwrap();
            fs::write(light.join("brightness"), format!("{now}\n")).unwrap();
            fs::write(light.join("max_brightness"), "10\n").unwrap();
        }
        fs::create_dir_all(dir.join("broken")).unwrap();
        let light = Backlight::find(&dir).unwrap();
        assert_eq!((light.name.as_str(), light.now, light.most), ("acpi", 7, 10));
        fs::remove_dir_all(&dir).unwrap();
        assert!(Backlight::find(&dir).is_none());
    }
}
