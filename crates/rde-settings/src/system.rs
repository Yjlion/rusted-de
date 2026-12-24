//! Facts about the computer, and changes that need an administrator.

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

const ADMIN: &str = "/usr/libexec/rde-admin";
pub const PACKAGES: &str = "/usr/libexec/rde-packages";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// The user cancelled or may not do this.
    Refused,
    Failed,
}

/// Blocks while polkit asks for the password.
pub fn admin(command: &str, value: &str) -> Outcome {
    match Command::new("pkexec").args([ADMIN, command, value]).stdin(Stdio::null()).status() {
        Ok(status) if status.success() => Outcome::Done,
        // The two codes pkexec itself uses for "dismissed" and "not authorised".
        Ok(status) if matches!(status.code(), Some(126 | 127)) => Outcome::Refused,
        Ok(status) => {
            rde_common::log!("rde-admin {command}: {status}");
            Outcome::Failed
        }
        Err(error) => {
            rde_common::log!("pkexec: {error}");
            Outcome::Failed
        }
    }
}

/// The key of the SSH server, as another computer shows it.
pub fn fingerprint() -> String {
    let output = Command::new("ssh-keygen")
        .args(["-l", "-f", "/etc/ssh/ssh_host_ed25519_key.pub"])
        .stderr(Stdio::null())
        .output();
    let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.split_whitespace().nth(1).unwrap_or_default().into()
}

/// Installs a package through the helper of the software program.
pub fn install(package: &str) -> Outcome {
    let arguments = [PACKAGES, "change", "add", package];
    let mut command = Command::new("pkexec");
    command.args(arguments).stdin(Stdio::null()).stdout(Stdio::null());
    match command.status() {
        Ok(status) if status.success() => Outcome::Done,
        Ok(status) if matches!(status.code(), Some(126 | 127)) => Outcome::Refused,
        result => {
            rde_common::log!("installing {package}: {result:?}");
            Outcome::Failed
        }
    }
}

/// Passwords go through standard input, because everybody can read arguments. `Err` tells
/// why the tool did not want to.
pub fn users(arguments: &[String], password: &str) -> Result<Outcome, rde_users::Refusal> {
    let run = || {
        let mut child = Command::new("pkexec")
            .arg("/usr/libexec/rde-users")
            // The word decides which question polkit asks.
            .args((arguments != ["own-password"]).then_some("manage"))
            .args(arguments)
            .stdin(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            // Closed already if the question for permission was dismissed.
            let _ = stdin.write_all(password.as_bytes());
        }
        child.wait()
    };
    let status = match run() {
        Ok(status) => status,
        Err(error) => {
            rde_common::log!("pkexec: {error}");
            return Ok(Outcome::Failed);
        }
    };
    match status.code() {
        Some(0) => Ok(Outcome::Done),
        Some(126 | 127) => Ok(Outcome::Refused),
        code => match code.and_then(rde_users::Refusal::from_code) {
            Some(refusal) => Err(refusal),
            None => {
                rde_common::log!("rde-users: {status}");
                Ok(Outcome::Failed)
            }
        },
    }
}

fn first_value(file: &str, key: &str, separator: char) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let (_, value) = text
        .lines()
        .filter_map(|line| line.split_once(separator))
        .find(|(name, _)| name.trim() == key)?;
    Some(value.trim().trim_matches('"').to_string())
}

pub struct About {
    pub system: String,
    pub kernel: String,
    pub processor: String,
    pub memory: String,
    pub disk: String,
    pub hostname: String,
}

fn size(bytes: u64) -> String {
    const GB: f64 = 1e9;
    let bytes = bytes as f64;
    if bytes < GB { format!("{:.0} MB", bytes / 1e6) } else { format!("{:.1} GB", bytes / GB) }
}

pub fn about() -> About {
    let kernel = rustix::system::uname();
    let text = |c: &std::ffi::CStr| c.to_string_lossy().into_owned();
    let memory = |key| {
        let value = first_value("/proc/meminfo", key, ':')?;
        Some(value.trim_end_matches(" kB").parse::<u64>().ok()? * 1024)
    };
    let used =
        |total: u64, free: u64| format!("{} / {}", size(total - free.min(total)), size(total));
    About {
        system: first_value("/etc/os-release", "PRETTY_NAME", '=').unwrap_or_default(),
        kernel: text(kernel.release()),
        processor: first_value("/proc/cpuinfo", "model name", ':').unwrap_or_default(),
        memory: memory("MemTotal")
            .zip(memory("MemAvailable"))
            .map(|(t, a)| used(t, a))
            .unwrap_or_default(),
        disk: rustix::fs::statvfs("/")
            .map(|s| used(s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize))
            .unwrap_or_default(),
        hostname: text(kernel.nodename()),
    }
}

/// Zone names from the time zone database, grouped by their first part.
pub fn zones() -> Vec<(String, Vec<String>)> {
    group_zones(&fs::read_to_string("/usr/share/zoneinfo/zone.tab").unwrap_or_default())
}

fn group_zones(table: &str) -> Vec<(String, Vec<String>)> {
    let mut regions = std::collections::BTreeMap::<String, Vec<String>>::new();
    for line in table.lines().filter(|l| !l.starts_with('#')) {
        if let Some((region, city)) = line.split('\t').nth(2).and_then(|z| z.split_once('/')) {
            regions.entry(region.into()).or_default().push(city.into());
        }
    }
    for cities in regions.values_mut() {
        cities.sort();
    }
    let mut regions: Vec<_> = regions.into_iter().collect();
    regions.push(("Etc".into(), vec!["UTC".into()]));
    regions
}

pub fn current_zone() -> Option<String> {
    let link = fs::canonicalize("/etc/localtime").ok()?;
    if let Ok(zone) = link.strip_prefix("/usr/share/zoneinfo") {
        return Some(zone.to_string_lossy().into_owned());
    }
    fs::read_to_string("/etc/timezone").ok().map(|text| text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions() {
        let table = "# c\nDE\t+5230+01322\tEurope/Berlin\tmost\nAR\t-3\tAmerica/Argentina/Salta\n\
                     AD\t+4\tEurope/Andorra\n";
        let zones = group_zones(table);
        assert_eq!(zones[0], ("America".into(), vec!["Argentina/Salta".into()]));
        assert_eq!(zones[1], ("Europe".into(), vec!["Andorra".into(), "Berlin".into()]));
        assert_eq!(zones[2].0, "Etc");
    }
}
