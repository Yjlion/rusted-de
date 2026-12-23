//! Volume and power, asked only when somebody looks at them.

use std::process::Command;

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
