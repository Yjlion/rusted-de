//! Addresses of this computer, whoever takes care of them.

use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    pub name: String,
    pub plugged: bool,
    pub wireless: bool,
    pub address: String,
}

/// Network cards and their addresses.
pub fn wires() -> Vec<Wire> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .map(|dir| dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.retain(|name| Path::new("/sys/class/net").join(name).join("device").exists());
    names.sort();
    let output = Command::new("ip")
        .args(["-o", "-4", "addr", "show"])
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let read = |name: &str, file: &str| {
        std::fs::read_to_string(format!("/sys/class/net/{name}/{file}")).unwrap_or_default()
    };
    names
        .into_iter()
        .map(|name| Wire {
            plugged: read(&name, "carrier").trim() == "1",
            wireless: Path::new("/sys/class/net").join(&name).join("wireless").exists(),
            address: address(&output, &name),
            name,
        })
        .collect()
}

/// `2: eth0    inet 10.0.2.15/24 brd …`
fn address(output: &str, name: &str) -> String {
    let words = output.lines().map(|l| l.split_whitespace().collect::<Vec<_>>());
    words
        .filter(|w| w.get(1) == Some(&name) && w.get(2) == Some(&"inet"))
        .find_map(|w| Some(w.get(3)?.split('/').next()?.to_string()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let text = "1: lo    inet 127.0.0.1/8 scope host lo\n2: eth0    inet 10.0.2.15/24 brd 1\n";
        assert_eq!(address(text, "eth0"), "10.0.2.15");
        assert_eq!(address(text, "wlan0"), "");
    }
}
