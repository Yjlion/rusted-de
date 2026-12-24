//! Keeps the screen on while a film runs. The panel, which switches it off, offers the
//! usual service for this.

use zbus::blocking::{Connection, connection::Builder};

const NAME: &str = "org.freedesktop.ScreenSaver";
const PATH: &str = "/org/freedesktop/ScreenSaver";

/// The wish ends with the connection, so nothing is left behind after a crash.
#[derive(Default)]
pub struct Screen {
    on: bool,
    wish: Option<Connection>,
}

impl Screen {
    pub fn keep_on(&mut self, on: bool) {
        // One attempt each time: other desktops may not have the service.
        if std::mem::replace(&mut self.on, on) != on {
            self.wish = if on {
                ask().inspect_err(|error| rde_common::log!("{NAME}: {error}")).ok()
            } else {
                None
            };
        }
    }
}

fn ask() -> zbus::Result<Connection> {
    let bus = match rde_common::desktop::session_bus() {
        Some((_, address)) => Builder::address(&*address.to_string_lossy())?.build()?,
        None => Connection::session()?,
    };
    bus.call_method(Some(NAME), PATH, Some(NAME), "Inhibit", &("rde-video", "video"))?;
    Ok(bus)
}
