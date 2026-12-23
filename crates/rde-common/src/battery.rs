//! Charge of the built-in batteries.

use std::fs;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: i32,
    pub charging: bool,
}

/// The level to warn about, once for each until the battery has been charged. `warned` is
/// what the last call left behind, at first `None`.
pub fn warning(battery: Battery, warned: &mut Option<i32>) -> Option<i32> {
    if battery.charging {
        *warned = None;
        return None;
    }
    let level = [5, 10].into_iter().find(|level| battery.percent <= *level)?;
    if warned.is_some_and(|last| last <= level) {
        return None;
    }
    *warned = Some(level);
    Some(level)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_warning_per_level() {
        let mut warned = None;
        let mut warn = |percent, charging| warning(Battery { percent, charging }, &mut warned);
        assert_eq!(warn(11, false), None);
        assert_eq!(warn(10, false), Some(10));
        assert_eq!(warn(9, false), None);
        assert_eq!(warn(5, false), Some(5));
        // Batteries do not always count downwards only.
        assert_eq!(warn(6, false), None);
        assert_eq!(warn(4, false), None);
        assert_eq!(warn(4, true), None);
        assert_eq!(warn(4, false), Some(5));
    }
}
