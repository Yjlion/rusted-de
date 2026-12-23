//! Screens through `wlr-randr`.

use serde::Deserialize;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh: f64,
    #[serde(default)]
    pub preferred: bool,
    #[serde(default)]
    pub current: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Output {
    pub name: String,
    pub description: Option<String>,
    pub enabled: bool,
    #[serde(default)]
    pub modes: Vec<Mode>,
    pub scale: Option<f64>,
}

pub const SCALES: [f64; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 3.0];

pub fn list() -> Vec<Output> {
    let output = Command::new("wlr-randr").arg("--json").stderr(Stdio::null()).output();
    let Ok(output) = output else { return Vec::new() };
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        rde_common::log!("wlr-randr: {error}");
        Vec::new()
    })
}

impl Output {
    pub fn mode(&self) -> usize {
        let find = |test: fn(&Mode) -> bool| self.modes.iter().position(test);
        find(|m| m.current).or_else(|| find(|m| m.preferred)).unwrap_or(0)
    }

    pub fn scale(&self) -> usize {
        let scale = self.scale.unwrap_or(1.0);
        let distance = |i: &usize| ((SCALES[*i] - scale).abs() * 1000.0) as u32;
        (0..SCALES.len()).min_by_key(distance).unwrap_or(0)
    }

    pub fn mode_names(&self) -> Vec<String> {
        let name = |m: &Mode| {
            let size = format!("{} × {}", m.width, m.height);
            if m.refresh > 0.0 { format!("{size}, {:.0} Hz", m.refresh) } else { size }
        };
        self.modes.iter().map(name).collect()
    }

    /// `wlr-randr` arguments, also the form kept in the configuration.
    pub fn arguments(&self, on: bool, mode: usize, scale: usize) -> String {
        if !on {
            return format!("--output {} --off", self.name);
        }
        let mut out = format!("--output {} --on", self.name);
        if let Some(mode) = self.modes.get(mode) {
            out += &format!(" --mode {}x{}", mode.width, mode.height);
            if mode.refresh > 0.0 {
                out += &format!("@{:.6}Hz", mode.refresh);
            }
        }
        out + &format!(" --scale {}", SCALES[scale.min(SCALES.len() - 1)])
    }
}

pub fn apply(arguments: &str) -> bool {
    let status = Command::new("wlr-randr").args(arguments.split_whitespace()).status();
    status.is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_and_arguments() {
        let text = r#"[{"name":"eDP-1","description":"Panel","make":null,"enabled":true,
            "modes":[{"width":1024,"height":768,"refresh":60.004,"preferred":true,"current":false},
                     {"width":800,"height":600,"refresh":0.0,"preferred":false,"current":true}],
            "position":{"x":0,"y":0},"scale":1.3},{"name":"VGA-1","description":null,"enabled":false}]"#;
        let outputs: Vec<Output> = serde_json::from_str(text).unwrap();
        let first = &outputs[0];
        assert_eq!((first.mode(), first.scale()), (1, 1));
        assert_eq!(first.mode_names(), ["1024 × 768, 60 Hz", "800 × 600"]);
        assert_eq!(
            first.arguments(true, 0, 0),
            "--output eDP-1 --on --mode 1024x768@60.004000Hz --scale 1"
        );
        assert_eq!(outputs[1].arguments(false, 0, 0), "--output VGA-1 --off");
    }
}
