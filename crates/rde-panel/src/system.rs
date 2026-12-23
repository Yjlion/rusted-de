//! Volume, power and screens, asked only when somebody looks at them.

use std::process::Command;
use std::sync::Mutex;

const SINK: &str = "@DEFAULT_AUDIO_SINK@";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    pub level: f32,
    pub muted: bool,
}

pub fn volume() -> Option<Volume> {
    let output = Command::new("wpctl").args(["get-volume", SINK]).output().ok()?;
    parse_volume(&String::from_utf8_lossy(&output.stdout))
}

fn parse_volume(text: &str) -> Option<Volume> {
    let mut words = text.strip_prefix("Volume:")?.split_whitespace();
    Some(Volume { level: words.next()?.parse().ok()?, muted: words.next() == Some("[MUTED]") })
}

/// `change` is a `wpctl` volume such as `0.42` or `5%+`.
pub fn set_volume(change: &str) {
    wpctl(&["set-volume", "-l", "1.0", SINK, change]);
}

struct Slide {
    level: Option<f32>,
    running: bool,
}

/// For a slider that is being dragged: old computers cannot start a program for every
/// movement, so a thread that lives as long as the dragging sets the newest value only.
pub fn slide_volume(level: f32) {
    static SLIDE: Mutex<Slide> = Mutex::new(Slide { level: None, running: false });
    let mut slide = SLIDE.lock().unwrap();
    slide.level = Some(level);
    if slide.running {
        return;
    }
    let spawned = std::thread::Builder::new().stack_size(64 * 1024).spawn(|| {
        loop {
            let level = {
                let mut slide = SLIDE.lock().unwrap();
                slide.running = slide.level.is_some();
                slide.level.take()
            };
            let Some(level) = level else { return };
            set_volume(&format!("{level:.2}"));
        }
    });
    slide.running = spawned.is_ok();
}

pub fn toggle_mute() {
    wpctl(&["set-mute", SINK, "toggle"]);
}

fn wpctl(args: &[&str]) {
    if let Err(error) = Command::new("wpctl").args(args).status() {
        rde_common::log!("wpctl: {error}");
    }
}

/// The saved `wlr-randr` arguments of screens that have just been plugged in. A screen that
/// was switched off comes back on: otherwise turning it on in the settings would not last.
pub fn arrivals<'a>(saved: &'a [String], before: &[String], now: &[String]) -> Vec<&'a str> {
    let new = |name: &str| now.iter().any(|n| n == name) && !before.iter().any(|b| b == name);
    let wanted = |line: &&str| {
        let mut words = line.split_whitespace();
        words.next() == Some("--output")
            && words.next().is_some_and(new)
            && words.next() == Some("--on")
    };
    saved.iter().map(String::as_str).filter(wanted).collect()
}

/// `arguments` are one line from the configuration.
pub fn arrange_screen(arguments: &str) {
    let command: Vec<&str> =
        std::iter::once("wlr-randr").chain(arguments.split_whitespace()).collect();
    if let Err(error) = rde_common::desktop::spawn(&command) {
        rde_common::log!("wlr-randr: {error}");
    }
}

/// Whether the locker is installed.
pub fn can_lock() -> bool {
    rde_common::desktop::in_path("rde-lock")
}

pub fn power(action: &str) {
    let result = match action {
        "lock" => rde_common::desktop::spawn(&["rde-lock"]),
        "logout" => rde_common::desktop::spawn(&["labwc", "--exit"]),
        "suspend" | "reboot" | "poweroff" => rde_common::desktop::spawn(&["loginctl", action]),
        _ => return,
    };
    if let Err(error) = result {
        rde_common::log!("{action}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpctl_output() {
        assert_eq!(parse_volume("Volume: 0.40\n"), Some(Volume { level: 0.4, muted: false }));
        assert_eq!(
            parse_volume("Volume: 1.00 [MUTED]\n"),
            Some(Volume { level: 1.0, muted: true })
        );
        assert_eq!(parse_volume(""), None);
    }

    #[test]
    fn screens_that_arrive() {
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let saved = names(&["--output VGA-1 --on --scale 1", "--output DP-1 --off", "nonsense"]);
        let laptop = names(&["eDP-1"]);
        let docked = names(&["eDP-1", "VGA-1", "DP-1"]);
        assert_eq!(arrivals(&saved, &laptop, &docked), [saved[0].as_str()]);
        assert!(arrivals(&saved, &docked, &docked).is_empty());
        assert!(arrivals(&saved, &docked, &laptop).is_empty());
    }
}
