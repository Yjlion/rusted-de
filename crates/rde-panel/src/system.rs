//! Battery, volume and power, asked only when somebody looks at them.

use std::fs;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: i32,
    pub charging: bool,
}

pub fn battery() -> Option<Battery> {
    let supplies = fs::read_dir("/sys/class/power_supply").ok()?;
    let mut found: Vec<Battery> = supplies
        .flatten()
        .filter_map(|entry| {
            let read = |name: &str| {
                fs::read_to_string(entry.path().join(name)).ok().map(|s| s.trim().to_string())
            };
            // `scope` is "Device" for the batteries of mice and headsets.
            if read("type")? != "Battery" || read("scope").as_deref() == Some("Device") {
                return None;
            }
            let percent = read("capacity")?.parse::<i32>().ok()?.clamp(0, 100);
            let charging = matches!(read("status").as_deref(), Some("Charging" | "Full"));
            Some(Battery { percent, charging })
        })
        .collect();
    let count = found.len() as i32;
    let first = found.pop()?;
    let percent = (first.percent + found.iter().map(|b| b.percent).sum::<i32>()) / count;
    Some(Battery { percent, charging: first.charging || found.iter().any(|b| b.charging) })
}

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

pub fn toggle_mute() {
    wpctl(&["set-mute", SINK, "toggle"]);
}

fn wpctl(args: &[&str]) {
    if let Err(error) = Command::new("wpctl").args(args).status() {
        rde_common::log!("wpctl: {error}");
    }
}

pub fn power(action: &str) {
    let result = match action {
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
}
