//! Wi-Fi through iwd, which does the scanning, passwords and addresses itself.
//! The thread exists from the first visit of the page until the program ends.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::blocking::fdo::ObjectManagerProxy;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

const IWD: &str = "net.connman.iwd";
const AGENT: &str = "/io/github/yjlion/RustedDE/WifiAgent";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub connected: bool,
    pub known: Option<String>,
    /// 0 to 100
    pub strength: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Ready { networks: Vec<Network>, scanning: bool },
    NoDevice,
    NotRunning,
    NotAllowed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    Passphrase,
    Other,
}

#[derive(Debug)]
pub enum Request {
    Refresh,
    Scan,
    Connect { path: String, passphrase: String },
    Disconnect,
    Forget(String),
}

pub enum Event {
    State(State),
    Connected(Result<(), Failure>),
}

type Properties = HashMap<String, OwnedValue>;

fn string(properties: &Properties, name: &str) -> String {
    let value = properties.get(name);
    value.and_then(|v| <&str>::try_from(v).ok()).unwrap_or_default().into()
}

fn flag(properties: &Properties, name: &str) -> bool {
    properties.get(name).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn path(properties: &Properties, name: &str) -> Option<String> {
    let value = properties.get(name)?;
    <&ObjectPath>::try_from(value).ok().map(|p| p.to_string())
}

/// iwd reports hundredths of dBm.
fn strength(signal: i16) -> i32 {
    ((i32::from(signal) / 100 + 90) * 100 / 50).clamp(5, 100)
}

/// Hands iwd the password that was typed before connecting.
struct Agent {
    passphrase: Arc<Mutex<String>>,
}

#[zbus::interface(name = "net.connman.iwd.Agent")]
impl Agent {
    fn release(&self) {}

    fn request_passphrase(&self, _network: ObjectPath<'_>) -> zbus::fdo::Result<String> {
        // Once: asking again means that it was wrong.
        let passphrase = std::mem::take(&mut *self.passphrase.lock().unwrap());
        if passphrase.is_empty() {
            return Err(zbus::fdo::Error::Failed("no passphrase".into()));
        }
        Ok(passphrase)
    }

    fn cancel(&self, _reason: &str) {}
}

struct Client {
    connection: Connection,
    passphrase: Arc<Mutex<String>>,
    agent_registered: bool,
    station: Option<String>,
}

impl Client {
    fn new() -> zbus::Result<Self> {
        let passphrase = Arc::new(Mutex::new(String::new()));
        let agent = Agent { passphrase: passphrase.clone() };
        let connection = zbus::blocking::connection::Builder::system()?
            .serve_at(AGENT, agent)?
            // Connecting can take long, but not forever.
            .method_timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self { connection, passphrase, agent_registered: false, station: None })
    }

    fn call(&self, object: &str, interface: &str, method: &str) -> zbus::Result<zbus::Message> {
        let interface = format!("{IWD}.{interface}");
        self.connection.call_method(Some(IWD), object, Some(interface.as_str()), method, &())
    }

    fn state(&mut self) -> zbus::Result<State> {
        let manager = ObjectManagerProxy::new(&self.connection, IWD, "/")?;
        let objects = manager.get_managed_objects()?;
        let find = |object: &str, interface: &str| -> Option<Properties> {
            let object = objects.iter().find(|(p, _)| p.as_str() == object)?.1;
            let name = format!("{IWD}.{interface}");
            let found = object.iter().find(|(i, _)| i.as_str() == name)?.1;
            found.iter().map(|(k, v)| Some((k.clone(), v.try_clone().ok()?))).collect()
        };
        let station = objects.keys().find(|p| find(p.as_str(), "Station").is_some());
        let Some(station) = station.map(|p| p.to_string()) else {
            self.station = None;
            return Ok(State::NoDevice);
        };
        let scanning = find(&station, "Station").is_some_and(|p| flag(&p, "Scanning"));
        let ordered: Vec<(OwnedObjectPath, i16)> =
            self.call(&station, "Station", "GetOrderedNetworks")?.body().deserialize()?;
        self.station = Some(station);
        let networks = ordered.into_iter().filter_map(|(object, signal)| {
            let properties = find(object.as_str(), "Network")?;
            Some(Network {
                path: object.to_string(),
                name: string(&properties, "Name"),
                kind: string(&properties, "Type"),
                connected: flag(&properties, "Connected"),
                known: path(&properties, "KnownNetwork"),
                strength: strength(signal),
            })
        });
        Ok(State::Ready { networks: networks.collect(), scanning })
    }

    fn connect(&mut self, network: &str, passphrase: String) -> Result<(), Failure> {
        if !self.agent_registered {
            let agent = ObjectPath::try_from(AGENT).unwrap();
            let result = self.connection.call_method(
                Some(IWD),
                "/net/connman/iwd",
                Some("net.connman.iwd.AgentManager"),
                "RegisterAgent",
                &(agent,),
            );
            self.agent_registered =
                result.inspect_err(|error| rde_common::log!("iwd agent: {error}")).is_ok();
        }
        let asked = !passphrase.is_empty();
        *self.passphrase.lock().unwrap() = passphrase;
        let result = self.call(network, "Network", "Connect");
        self.passphrase.lock().unwrap().clear();
        let Err(error) = result else { return Ok(()) };
        rde_common::log!("iwd: {error}");
        let name = match &error {
            zbus::Error::MethodError(name, ..) => name.as_str(),
            _ => "",
        };
        // A wrong password only shows as a failed handshake.
        let password = name.ends_with(".InvalidFormat") || asked && name.ends_with(".Failed");
        Err(if password { Failure::Passphrase } else { Failure::Other })
    }
}

fn explain(error: &zbus::Error) -> State {
    let name = match error {
        zbus::Error::MethodError(name, ..) => name.as_str(),
        zbus::Error::FDO(error) => {
            return match **error {
                zbus::fdo::Error::AccessDenied(_) => State::NotAllowed,
                _ => State::NotRunning,
            };
        }
        _ => "",
    };
    if name.ends_with(".AccessDenied") { State::NotAllowed } else { State::NotRunning }
}

pub fn start(event: impl Fn(Event) + Send + 'static) -> Sender<Request> {
    let (sender, commands) = channel();
    std::thread::spawn(move || work(commands, event));
    sender
}

fn work(commands: Receiver<Request>, event: impl Fn(Event)) {
    let mut client = None;
    for command in commands {
        if client.is_none() {
            client = Client::new().inspect_err(|e| rde_common::log!("system bus: {e}")).ok();
        }
        let Some(client) = &mut client else {
            event(Event::State(State::NotRunning));
            continue;
        };
        let station = client.station.clone();
        let result = match (command, station) {
            (Request::Scan, Some(station)) => client.call(&station, "Station", "Scan").map(drop),
            (Request::Disconnect, Some(station)) => {
                client.call(&station, "Station", "Disconnect").map(drop)
            }
            (Request::Forget(path), _) => client.call(&path, "KnownNetwork", "Forget").map(drop),
            (Request::Connect { path, passphrase }, _) => {
                event(Event::Connected(client.connect(&path, passphrase)));
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            // For example a scan while one is running.
            rde_common::log!("iwd: {error}");
        }
        event(Event::State(client.state().unwrap_or_else(|error| explain(&error))));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    pub name: String,
    pub up: bool,
    pub address: String,
}

/// Network cards and their addresses.
pub fn wires() -> Vec<Wire> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .map(|dir| dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.retain(|name| std::path::Path::new("/sys/class/net").join(name).join("device").exists());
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
            up: read(&name, "carrier").trim() == "1",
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
    fn signal() {
        assert_eq!((strength(-4000), strength(-6500), strength(-10000)), (100, 50, 5));
    }

    #[test]
    fn addresses() {
        let text = "1: lo    inet 127.0.0.1/8 scope host lo\n2: eth0    inet 10.0.2.15/24 brd 1\n";
        assert_eq!(address(text, "eth0"), "10.0.2.15");
        assert_eq!(address(text, "wlan0"), "");
    }
}
