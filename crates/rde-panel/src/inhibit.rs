//! `org.freedesktop.ScreenSaver`: video players and browsers ask here that the screen stays
//! on. A wish ends when it is taken back or when the program is gone.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use zbus::blocking::{Connection, fdo::DBusProxy};
use zbus::fdo::RequestNameFlags;
use zbus::message::Header;
use zbus::names::{BusName, UniqueName};

const NAME: &str = "org.freedesktop.ScreenSaver";
/// Firefox uses the second one.
const PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];
/// More than this from one program can only be a mistake.
const MAX_WISHES: usize = 32;

#[derive(Default)]
struct Wishes {
    last: u32,
    /// Who has asked, by the number of the wish.
    open: HashMap<u32, String>,
    /// Programs whose end is being waited for.
    watched: HashSet<String>,
}

impl Wishes {
    fn add(&mut self, who: &str) -> Option<u32> {
        if self.open.values().filter(|other| *other == who).count() >= MAX_WISHES {
            return None;
        }
        loop {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.open.contains_key(&self.last) {
                self.open.insert(self.last, who.into());
                return Some(self.last);
            }
        }
    }

    /// Nobody can take back the wish of somebody else.
    fn remove(&mut self, id: u32, who: &str) {
        if self.open.get(&id).is_some_and(|owner| owner == who) {
            self.open.remove(&id);
        }
    }

    fn gone(&mut self, who: &str) {
        self.open.retain(|_, owner| owner != who);
        self.watched.remove(who);
    }
}

#[derive(Clone)]
struct Server {
    wishes: Arc<Mutex<Wishes>>,
    /// Whether the screen has to stay on.
    tell: fn(bool),
}

impl Server {
    fn change<T>(&self, change: impl FnOnce(&mut Wishes) -> T) -> T {
        let mut wishes = self.wishes.lock().unwrap();
        let before = wishes.open.is_empty();
        let result = change(&mut wishes);
        let after = wishes.open.is_empty();
        if before != after {
            (self.tell)(!after);
        }
        result
    }

    /// Waits for the end of a program in a thread that ends with it.
    fn watch(&self, bus: Connection, who: UniqueName<'static>) {
        let server = self.clone();
        std::thread::spawn(move || {
            if let Err(error) = wait_for_end(&bus, &who) {
                rde_common::log!("{NAME}: {error}");
            }
            server.change(|wishes| wishes.gone(&who));
        });
    }
}

fn wait_for_end(bus: &Connection, who: &UniqueName) -> zbus::Result<()> {
    let proxy = DBusProxy::new(bus)?;
    let mut changes = proxy.receive_name_owner_changed_with_args(&[(0, who.as_str())])?;
    // It may have ended before we listened.
    if proxy.name_has_owner(BusName::from(who.clone()))? {
        changes.next();
    }
    Ok(())
}

#[zbus::interface(name = "org.freedesktop.ScreenSaver")]
impl Server {
    fn inhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
        _application: &str,
        _reason: &str,
    ) -> zbus::fdo::Result<u32> {
        let who = header.sender().ok_or_else(|| zbus::fdo::Error::Failed("no sender".into()))?;
        let (id, new) = self.change(|wishes| {
            let id = wishes.add(who);
            (id, id.is_some() && wishes.watched.insert(who.to_string()))
        });
        if new {
            self.watch(bus.clone().into(), who.to_owned());
        }
        id.ok_or_else(|| zbus::fdo::Error::LimitsExceeded("too many".into()))
    }

    fn un_inhibit(&self, #[zbus(header)] header: Header<'_>, cookie: u32) {
        if let Some(who) = header.sender() {
            self.change(|wishes| wishes.remove(cookie, who));
        }
    }
}

/// Offers the service, unless another program does so already.
pub fn serve(bus: &Connection, tell: fn(bool)) {
    let server = Server { wishes: Arc::default(), tell };
    let result = PATHS
        .iter()
        .try_for_each(|path| bus.object_server().at(*path, server.clone()).map(drop))
        .and_then(|()| bus.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into()));
    if let Err(error) = result {
        rde_common::log!("{NAME}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_takes_back() {
        let mut wishes = Wishes::default();
        let id = wishes.add(":1.5").unwrap();
        wishes.remove(id, ":1.6");
        assert_eq!(wishes.open.len(), 1);
        wishes.remove(id, ":1.5");
        assert!(wishes.open.is_empty());
    }

    #[test]
    fn a_program_that_ends_leaves_nothing() {
        let mut wishes = Wishes::default();
        wishes.add(":1.5");
        wishes.add(":1.5");
        let other = wishes.add(":1.6").unwrap();
        wishes.gone(":1.5");
        assert_eq!(wishes.open.keys().copied().collect::<Vec<_>>(), [other]);
    }

    #[test]
    fn numbers_and_limit() {
        let mut wishes = Wishes { last: u32::MAX, ..Wishes::default() };
        assert_eq!(wishes.add("a"), Some(1));
        for _ in 1..MAX_WISHES {
            assert!(wishes.add("a").is_some());
        }
        assert_eq!(wishes.add("a"), None);
        assert!(wishes.add("b").is_some());
    }
}
