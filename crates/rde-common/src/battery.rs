//! Charge of the built-in batteries.

use std::fs;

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
