//! PipeWire devices through `wpctl`.

use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub default: bool,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Devices {
    pub speakers: Vec<Device>,
    pub microphones: Vec<Device>,
}

/// `None` if PipeWire does not answer.
pub fn devices() -> Option<Devices> {
    let output = Command::new("wpctl").arg("status").stderr(Stdio::null()).output().ok()?;
    output.status.success().then(|| parse(&String::from_utf8_lossy(&output.stdout)))
}

fn parse(status: &str) -> Devices {
    let mut devices = Devices::default();
    let (mut group, mut section) = ("", "");
    for line in status.lines() {
        if line.starts_with(char::is_alphabetic) {
            group = line.trim();
            continue;
        }
        let line = line.trim_matches(|c: char| c.is_whitespace() || "├└─│".contains(c));
        if let Some(name) = line.strip_suffix(':') {
            section = name;
            continue;
        }
        let list = match (group, section) {
            ("Audio", "Sinks") => &mut devices.speakers,
            ("Audio", "Sources") => &mut devices.microphones,
            _ => continue,
        };
        list.extend(parse_device(line));
    }
    devices
}

/// `*   42. Test Speaker                        [vol: 1.00 MUTED]`
fn parse_device(line: &str) -> Option<Device> {
    let default = line.starts_with('*');
    let (id, rest) = line.trim_start_matches(['*', ' ']).split_once(". ")?;
    let (name, volume) = rest.rsplit_once("[vol:")?;
    let volume = volume.trim_end_matches(']');
    Some(Device {
        id: id.parse().ok()?,
        name: name.trim().into(),
        default,
        volume: volume.split_whitespace().next()?.parse().ok()?,
        muted: volume.contains("MUTED"),
    })
}

pub fn control(args: &[&str]) {
    match Command::new("wpctl").args(args).stderr(Stdio::null()).status() {
        Ok(status) if status.success() => {}
        Ok(status) => rde_common::log!("wpctl {args:?}: {status}"),
        Err(error) => rde_common::log!("wpctl: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status() {
        let devices = parse(
            "PipeWire 'pipewire-0' [1.6.12]\n └─ Clients:\n        31. WirePlumber   [1.6.12]\n\n\
             Audio\n ├─ Devices:\n │      40. Built-in Audio   [alsa]\n │  \n ├─ Sinks:\n\
             │  *   42. Test. Speaker [x]          [vol: 0.45 MUTED]\n │      43. HDMI  [vol: 1.00]\n\
             │  \n ├─ Sources:\n │  *   47. Mic   [vol: 1.00]\n │  \n └─ Streams:\n\n\
             Video\n ├─ Sources:\n │  *   50. Camera   [vol: 1.00]\n",
        );
        let names = |list: &[Device]| list.iter().map(|d| d.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&devices.speakers), ["Test. Speaker [x]", "HDMI"]);
        assert_eq!(names(&devices.microphones), ["Mic"]);
        let first = &devices.speakers[0];
        assert!(first.default && first.muted && first.id == 42 && first.volume == 0.45);
    }
}
