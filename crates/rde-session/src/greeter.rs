//! The login screen: `cage` with one window. A compositor of this kind cannot change
//! its keyboard layout, so choosing another one starts it again.

use rde_common::greeter::{CHANGED_LAYOUT, State};
use rde_common::{Config, labwc, locale};
use std::io;
use std::process::Command;

pub fn run() -> io::Result<()> {
    let config = Config::load();
    loop {
        let state = State::load();
        let layout = state.layout.as_ref().filter(|l| config.input.layouts.contains(l));
        let layout = layout.or(config.input.layouts.first()).map_or("us", String::as_str);
        let language = locale::find(match &state.language {
            Some(language) => language,
            None => locale::current(&config).code,
        });
        let mut command = Command::new("cage");
        command.args(["-s", "--", "rde-greeter"]);
        command.env("LANG", language.posix);
        command.env("XCURSOR_THEME", labwc::CURSORS);
        command.envs(labwc::xkb_environment(layout));
        crate::choose_renderer(&config, &mut command);
        let status = command.status()?;
        if status.code() != Some(CHANGED_LAYOUT) {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(status.to_string()))
            };
        }
    }
}
