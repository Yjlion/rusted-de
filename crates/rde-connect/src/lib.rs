//! NetworkManager and BlueZ, for the panel and the settings. Each has one thread that
//! does what it is told and one that sleeps until something changes.

pub mod bluetooth;
pub mod network;

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use zbus::blocking::fdo::{DBusProxy, ObjectManagerProxy};
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

type Properties = HashMap<String, OwnedValue>;

/// Everything a service tells about itself, in one answer.
struct Objects(HashMap<OwnedObjectPath, HashMap<String, Properties>>);

impl Objects {
    fn load(bus: &Connection, service: &'static str, path: &'static str) -> zbus::Result<Self> {
        let objects = ObjectManagerProxy::new(bus, service, path)?.get_managed_objects()?;
        let plain = objects.into_iter().map(|(path, interfaces)| {
            let interfaces = interfaces.into_iter().map(|(name, values)| {
                (name.to_string(), values.into_iter().collect::<Properties>())
            });
            (path, interfaces.collect())
        });
        Ok(Self(plain.collect()))
    }

    fn get(&self, path: &str, interface: &str) -> Option<&Properties> {
        let path = ObjectPath::try_from(path).ok()?;
        self.0.get(&OwnedObjectPath::from(path))?.get(interface)
    }

    /// All objects with this interface, in a fixed order.
    fn with(&self, interface: &str) -> Vec<(&str, &Properties)> {
        let found =
            self.0.iter().filter_map(|(path, all)| Some((path.as_str(), all.get(interface)?)));
        let mut found: Vec<_> = found.collect();
        found.sort_by_key(|(path, _)| (path.len(), *path));
        found
    }
}

fn text(properties: &Properties, name: &str) -> String {
    let value = properties.get(name);
    value.and_then(|v| <&str>::try_from(v).ok()).unwrap_or_default().into()
}

fn flag(properties: &Properties, name: &str) -> bool {
    properties.get(name).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn number(properties: &Properties, name: &str) -> u32 {
    let Some(value) = properties.get(name) else { return 0 };
    u32::try_from(value).or_else(|_| u8::try_from(value).map(u32::from)).unwrap_or(0)
}

/// `/` stands for nothing.
fn path(properties: &Properties, name: &str) -> Option<String> {
    let value = properties.get(name)?;
    let path = <&ObjectPath>::try_from(value).ok()?;
    (path.as_str() != "/").then(|| path.to_string())
}

fn error_name(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(name, ..) => name.to_string(),
        zbus::Error::FDO(error) => match **error {
            zbus::fdo::Error::AccessDenied(_) => "org.freedesktop.DBus.Error.AccessDenied".into(),
            zbus::fdo::Error::ServiceUnknown(_) => {
                "org.freedesktop.DBus.Error.ServiceUnknown".into()
            }
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Calls back whenever a signal fits one of the rules. The thread sleeps in between and
/// lives as long as the program.
fn watch(rules: Vec<String>, changed: impl Fn() + Send + 'static) {
    let run = move || -> zbus::Result<()> {
        let bus = Connection::system()?;
        let messages = MessageIterator::from(&bus);
        let daemon = DBusProxy::new(&bus)?;
        for rule in &rules {
            daemon.add_match_rule(rule.as_str().try_into()?)?;
        }
        for message in messages {
            // Not the greeting of the bus itself.
            let message = message?;
            let header = message.header();
            if header.message_type() == Type::Signal
                && header.member().is_some_and(|name| name.as_str() != "NameAcquired")
            {
                changed();
            }
        }
        Ok(())
    };
    std::thread::spawn(move || {
        if let Err(error) = run() {
            rde_common::log!("system bus: {error}");
        }
    });
}

/// Requests in order, but several wishes to look again at once become one.
struct Requests<R> {
    receiver: Receiver<R>,
}

impl<R> Requests<R> {
    fn next(&self, refresh: impl Fn(&R) -> bool) -> Option<R> {
        let request = self.receiver.recv().ok()?;
        if refresh(&request) {
            while let Ok(following) = self.receiver.try_recv() {
                if !refresh(&following) {
                    // Every request ends with a look at the new state.
                    return Some(following);
                }
            }
        }
        Some(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshes_melt_together() {
        let (sender, receiver) = std::sync::mpsc::channel();
        [0, 0, 1, 2, 0, 0].into_iter().for_each(|n| sender.send(n).unwrap());
        drop(sender);
        let requests = Requests { receiver };
        let all: Vec<i32> = std::iter::from_fn(|| requests.next(|r| *r == 0)).collect();
        assert_eq!(all, [1, 2, 0]);
    }
}
