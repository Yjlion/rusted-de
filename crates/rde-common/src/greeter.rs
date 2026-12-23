//! What the login screen remembers from one login to the next.

use crate::config::write_atomic;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::{fs, io};

/// Exit code of `rde-greeter` that asks for a restart with the new layout.
pub const CHANGED_LAYOUT: i32 = 10;

/// Belongs to the user `greetd`, who also owns the directory.
const FILE: &str = "/var/lib/greetd/rusted-de.toml";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub user: Option<String>,
    pub session: Option<String>,
    pub language: Option<String>,
    pub layout: Option<String>,
    /// Whether the keyboard on the screen is open.
    pub keyboard: bool,
}

impl State {
    pub fn load() -> Self {
        let text = fs::read_to_string(FILE).unwrap_or_default();
        toml::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write_atomic(Path::new(FILE), text.as_bytes())
    }
}
