//! NetworkManager. It scans, keeps the passwords and gets the addresses; here are only
//! the wishes of the person in front of the screen.

use crate::{Objects, Properties, Requests, error_name, flag, number, path, text, watch};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";

const ETHERNET: u32 = 1;
const WIFI: u32 = 2;
const DEVICE_UNMANAGED: u32 = 10;
/// From here on a device is connecting, at the second one it is connected.
const DEVICE_PREPARE: u32 = 40;
const DEVICE_ACTIVATED: u32 = 100;
const DEVICE_FAILED: u32 = 120;

type Section = HashMap<String, OwnedValue>;
type Profile = HashMap<String, Section>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub name: String,
    pub device: String,
    /// The access point with the best signal.
    pub access_point: String,
    /// The saved connection, if there is one.
    pub profile: Option<String>,
    /// 0 to 100
    pub strength: i32,
    pub secured: bool,
    /// Needs more than a password.
    pub enterprise: bool,
    pub connected: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wire {
    pub name: String,
    pub device: String,
    pub plugged: bool,
    pub connected: bool,
    pub address: String,
    pub profile: Option<String>,
}

/// What the panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    None,
    Connecting,
    Wired,
    /// With its strength.
    Wifi(i32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub link: Link,
    /// There is an adapter for Wi-Fi.
    pub has_wifi: bool,
    pub wifi_device: Option<String>,
    pub wifi_on: bool,
    /// Off by a switch on the computer, which no program can turn.
    pub wifi_blocked: bool,
    pub networks: Vec<Network>,
    pub wires: Vec<Wire>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Absent {
    NotRunning,
    NotAllowed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    Password,
    NotFound,
    NotAllowed,
    Other,
}

/// How a saved connection gets its address. Empty texts mean "not given".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub profile: String,
    pub name: String,
    pub automatic: bool,
    /// Such as `192.168.1.20/24`.
    pub address: String,
    pub gateway: String,
    /// With commas.
    pub dns: String,
    pub autoconnect: bool,
}

#[derive(Debug)]
pub enum Request {
    Refresh,
    Scan,
    /// Without a password: open, or the saved one.
    Connect {
        network: Network,
        password: String,
    },
    ConnectHidden {
        device: String,
        name: String,
        password: String,
    },
    /// Turns a cable or a Wi-Fi off until the next wish.
    Disconnect(String),
    /// Connects a cable again.
    Plug {
        device: String,
        profile: Option<String>,
    },
    Forget(String),
    SwitchWifi(bool),
    Read(String),
    Save(Details),
}

#[derive(Debug)]
pub enum Event {
    State(Result<State, Absent>),
    Connected(Result<(), Failure>),
    Details(Details),
    Saved(Result<(), Failure>),
}

/// The names of networks need not be text.
fn ssid(properties: &Properties) -> Vec<u8> {
    let value = properties.get("Ssid").and_then(|v| v.try_clone().ok());
    value.and_then(|v| Vec::<u8>::try_from(v).ok()).unwrap_or_default()
}

/// Whether an access point wants a password, and whether it wants more than that.
fn security(properties: &Properties) -> (bool, bool) {
    const PRIVACY: u32 = 1;
    const ENTERPRISE: u32 = 0x200 | 0x2000;
    /// Encrypted, but without a password.
    const OPEN: u32 = 0x800 | 0x1000;
    let keys = number(properties, "WpaFlags") | number(properties, "RsnFlags");
    let private = number(properties, "Flags") & PRIVACY != 0;
    let with_password = keys & !0xff & !OPEN & !ENTERPRISE != 0;
    let enterprise = keys & ENTERPRISE != 0 && !with_password;
    (with_password || enterprise || private && keys == 0, enterprise)
}

fn describe(objects: &Objects, saved: &[(String, Vec<u8>)]) -> State {
    let none = Properties::new();
    let root = objects.get(ROOT, SERVICE).unwrap_or(&none);
    let mut state = State {
        wifi_on: flag(root, "WirelessEnabled"),
        wifi_blocked: !flag(root, "WirelessHardwareEnabled"),
        ..State::default()
    };
    let mut connecting = false;
    let mut networks: Vec<(Vec<u8>, Network)> = Vec::new();
    let mut wifi_link = None;
    for (device, properties) in objects.with(DEVICE) {
        let kind = number(properties, "DeviceType");
        let progress = number(properties, "State");
        if progress <= DEVICE_UNMANAGED || (kind != ETHERNET && kind != WIFI) {
            continue;
        }
        connecting |= (DEVICE_PREPARE..DEVICE_ACTIVATED).contains(&progress);
        let active = path(properties, "ActiveConnection").and_then(|p| objects.get(&p, ACTIVE));
        let profile = active.and_then(|active| path(active, "Connection"));
        let connected = progress == DEVICE_ACTIVATED;
        if kind == ETHERNET {
            // Bridges and the like of other programs say nothing about a cable.
            let wired = objects.get(device, &format!("{DEVICE}.Wired"));
            let known = path_list(properties, "AvailableConnections");
            state.wires.push(Wire {
                name: text(properties, "Interface"),
                device: device.into(),
                plugged: wired.is_some_and(|w| flag(w, "Carrier")),
                connected,
                address: address(objects, properties),
                profile: profile.or_else(|| known.into_iter().next()),
            });
            continue;
        }
        state.has_wifi = true;
        state.wifi_device.get_or_insert_with(|| device.into());
        let current = objects
            .get(device, WIRELESS)
            .and_then(|wireless| path(wireless, "ActiveAccessPoint"))
            .filter(|_| connected);
        let points = objects.get(device, WIRELESS).map(|w| path_list(w, "AccessPoints"));
        for point in points.unwrap_or_default() {
            let Some(found) = objects.get(&point, ACCESS_POINT) else { continue };
            let name = ssid(found);
            // Hidden ones have no name or only zeros.
            if name.iter().all(|b| *b == 0) {
                continue;
            }
            let strength = number(found, "Strength") as i32;
            let connected = current.as_ref() == Some(&point);
            if connected {
                wifi_link = Some(strength);
            }
            let (secured, enterprise) = security(found);
            let old =
                networks.iter_mut().find(|(n, network)| *n == name && network.device == device);
            if let Some((_, old)) = old {
                // Several access points with one name are one network.
                old.connected |= connected;
                if strength > old.strength {
                    (old.strength, old.access_point) = (strength, point);
                }
                continue;
            }
            let known = saved.iter().find(|(_, ssid)| *ssid == name).map(|(path, _)| path.clone());
            let network = Network {
                name: String::from_utf8_lossy(&name).into_owned(),
                device: device.into(),
                access_point: point,
                profile: known,
                strength,
                secured,
                enterprise,
                connected,
            };
            networks.push((name, network));
        }
    }
    state.networks = networks.into_iter().map(|(_, network)| network).collect();
    state.networks.sort_by(|a, b| {
        // In steps, so that the rows do not jump about all the time.
        let key = |n: &Network| (!n.connected, n.profile.is_none(), -(n.strength / 20));
        key(a).cmp(&key(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    state.link = if state.wires.iter().any(|wire| wire.connected) {
        Link::Wired
    } else if let Some(strength) = wifi_link {
        Link::Wifi(strength)
    } else if connecting {
        Link::Connecting
    } else {
        Link::None
    };
    state
}

fn path_list(properties: &Properties, name: &str) -> Vec<String> {
    let value = properties.get(name).and_then(|v| v.try_clone().ok());
    let paths = value.and_then(|v| Vec::<OwnedObjectPath>::try_from(v).ok()).unwrap_or_default();
    paths.into_iter().map(|p| p.to_string()).collect()
}

fn address(objects: &Objects, device: &Properties) -> String {
    let find = || {
        let config = objects.get(&path(device, "Ip4Config")?, IP4)?;
        let data = config.get("AddressData")?.try_clone().ok()?;
        let data = Vec::<HashMap<String, OwnedValue>>::try_from(data).ok()?;
        Some(text(data.first()?, "address"))
    };
    find().unwrap_or_default()
}

struct Client {
    bus: Connection,
}

impl Client {
    fn new() -> zbus::Result<Self> {
        let bus = zbus::blocking::connection::Builder::system()?
            .method_timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self { bus })
    }

    fn proxy<'a>(&self, path: &'a str, interface: &'a str) -> zbus::Result<Proxy<'a>> {
        Proxy::new(&self.bus, SERVICE, path, interface)
    }

    fn objects(&self) -> zbus::Result<Objects> {
        Objects::load(&self.bus, SERVICE, "/org/freedesktop")
    }

    fn profile(&self, path: &str) -> zbus::Result<Profile> {
        self.proxy(path, PROFILE)?.call("GetSettings", &())
    }

    /// The saved Wi-Fi connections and their names on the air.
    fn saved(&self, objects: &Objects) -> Vec<(String, Vec<u8>)> {
        let profiles = objects.with(PROFILE);
        let named = profiles.into_iter().filter_map(|(path, _)| {
            let profile = self.profile(path).ok()?;
            let ssid = profile.get("802-11-wireless")?.get("ssid")?.try_clone().ok()?;
            Some((path.to_string(), Vec::<u8>::try_from(ssid).ok()?))
        });
        named.collect()
    }

    fn state(&self) -> zbus::Result<State> {
        let objects = self.objects()?;
        // The service may run without managing anything yet.
        let saved = self.saved(&objects);
        Ok(describe(&objects, &saved))
    }

    fn scan(&self) -> zbus::Result<()> {
        for (device, _) in self.objects()?.with(WIRELESS) {
            let options = HashMap::<&str, Value>::new();
            // Refused if the last one was a moment ago, which is no problem.
            let _: zbus::Result<()> =
                self.proxy(device, WIRELESS)?.call("RequestScan", &(options,));
        }
        Ok(())
    }

    /// Starts a new connection, for everybody if that is allowed.
    fn add(&self, profile: &Profile, device: &str, point: &str) -> zbus::Result<(String, String)> {
        let root = self.proxy(ROOT, SERVICE)?;
        let add = |profile: &Profile| -> zbus::Result<(String, String)> {
            let place = (ObjectPath::try_from(device)?, ObjectPath::try_from(point)?);
            let (saved, active): (OwnedObjectPath, OwnedObjectPath) =
                root.call("AddAndActivateConnection", &(profile, place.0, place.1))?;
            Ok((saved.to_string(), active.to_string()))
        };
        match add(profile) {
            Err(error) if error_name(&error).ends_with(".PermissionDenied") => {
                let user = std::env::var("USER").unwrap_or_default();
                let mut own: Profile = HashMap::new();
                for (name, section) in profile {
                    own.insert(name.clone(), copy(section)?);
                }
                let only = Value::from(vec![format!("user:{user}:")]);
                own.entry("connection".into())
                    .or_default()
                    .insert("permissions".into(), OwnedValue::try_from(only)?);
                add(&own)
            }
            result => result,
        }
    }

    fn activate(&self, profile: &str, device: &str, point: &str) -> zbus::Result<String> {
        let arguments = (
            ObjectPath::try_from(profile)?,
            ObjectPath::try_from(device)?,
            ObjectPath::try_from(point)?,
        );
        let active: OwnedObjectPath =
            self.proxy(ROOT, SERVICE)?.call("ActivateConnection", &arguments)?;
        Ok(active.to_string())
    }

    /// Waits until a connection stands or has failed.
    fn wait(&self, active: &str, failures: &Failures) -> Result<(), Failure> {
        const UP: u32 = 2;
        let end = Instant::now() + Duration::from_secs(60);
        let state =
            || -> Option<u32> { self.proxy(active, ACTIVE).ok()?.get_property("State").ok() };
        while Instant::now() < end {
            match state() {
                Some(UP) => return Ok(()),
                // Gone, or on its way down.
                None | Some(3 | 4) => {
                    let reason = failures.next(Duration::from_millis(500));
                    return Err(explain(reason.unwrap_or(0)));
                }
                _ => {
                    if let Some(reason) = failures.next(Duration::from_millis(300)) {
                        return Err(explain(reason));
                    }
                }
            }
        }
        Err(Failure::Other)
    }

    /// `begun` runs as soon as there is something to wait for.
    fn connect(
        &self,
        network: &Network,
        password: String,
        begun: &dyn Fn(),
    ) -> Result<(), Failure> {
        if let Some(profile) = network.profile.as_deref().filter(|_| password.is_empty()) {
            let failures = Failures::of(&network.device);
            let active = self
                .activate(profile, &network.device, &network.access_point)
                .map_err(|error| failure(&error))?;
            begun();
            return self.wait(&active, &failures);
        }
        // What the profile leaves out NetworkManager reads from the access point.
        let mut profile = Profile::new();
        if !password.is_empty() {
            profile.insert("802-11-wireless-security".into(), section([("psk", password.into())]));
        }
        self.try_new(&profile, &network.device, &network.access_point, begun)?;
        // The old one had another password.
        if let Some(old) = &network.profile {
            self.forget(old).unwrap_or_else(|error| rde_common::log!("NetworkManager: {error}"));
        }
        Ok(())
    }

    fn connect_hidden(
        &self,
        device: &str,
        name: &str,
        password: String,
        begun: &dyn Fn(),
    ) -> Result<(), Failure> {
        let wireless = section([
            ("ssid", Value::from(name.as_bytes().to_vec())),
            ("hidden", Value::from(true)),
        ]);
        let mut profile = Profile::new();
        profile.insert(
            "connection".into(),
            section([("id", name.into()), ("type", "802-11-wireless".into())]),
        );
        profile.insert("802-11-wireless".into(), wireless);
        if !password.is_empty() {
            let security = section([("key-mgmt", "wpa-psk".into()), ("psk", password.into())]);
            profile.insert("802-11-wireless-security".into(), security);
        }
        self.try_new(&profile, device, "/", begun)
    }

    /// Does not keep a connection that never worked.
    fn try_new(
        &self,
        profile: &Profile,
        device: &str,
        point: &str,
        begun: &dyn Fn(),
    ) -> Result<(), Failure> {
        let failures = Failures::of(device);
        let (saved, active) = self.add(profile, device, point).map_err(|error| failure(&error))?;
        begun();
        let result = self.wait(&active, &failures);
        if result.is_err() {
            let _ = self.forget(&saved);
        }
        result
    }

    fn forget(&self, profile: &str) -> zbus::Result<()> {
        self.proxy(profile, PROFILE)?.call("Delete", &())
    }

    fn details(&self, path: &str) -> zbus::Result<Details> {
        Ok(read_details(path, &self.profile(path)?))
    }

    fn save(&self, details: &Details) -> Result<(), Failure> {
        let run = || -> zbus::Result<()> {
            let mut profile = self.profile(&details.profile)?;
            write_details(details, &mut profile)?;
            self.proxy(&details.profile, PROFILE)?.call::<_, _, ()>("Update", &(profile,))?;
            // Changes nothing for a connection that is not in use.
            for (_, active) in self.objects()?.with(ACTIVE) {
                if crate::path(active, "Connection").as_ref() != Some(&details.profile) {
                    continue;
                }
                if let Some(device) = path_list(active, "Devices").first() {
                    self.activate(&details.profile, device, "/")?;
                }
            }
            Ok(())
        };
        run().map_err(|error| failure(&error))
    }
}

/// Why a device could not connect. NetworkManager forgets it within milliseconds, too fast
/// for asking, so this has to listen from before the attempt.
struct Failures {
    bus: Option<Connection>,
    reasons: Receiver<u32>,
}

impl Failures {
    fn of(device: &str) -> Self {
        let (sender, reasons) = channel();
        let rule = format!(
            "type='signal',sender='{SERVICE}',path='{device}',interface='{DEVICE}',\
             member='StateChanged'"
        );
        let listen = || -> zbus::Result<Connection> {
            let bus = Connection::system()?;
            let messages = MessageIterator::from(&bus);
            zbus::blocking::fdo::DBusProxy::new(&bus)?.add_match_rule(rule.as_str().try_into()?)?;
            std::thread::spawn(move || {
                for message in messages.map_while(Result::ok) {
                    // Every other message has another shape.
                    if let Ok((DEVICE_FAILED, _, reason)) =
                        message.body().deserialize::<(u32, u32, u32)>()
                        && sender.send(reason).is_err()
                    {
                        break;
                    }
                }
            });
            Ok(bus)
        };
        let bus = listen().inspect_err(|e| rde_common::log!("system bus: {e}")).ok();
        Self { bus, reasons }
    }

    fn next(&self, patience: Duration) -> Option<u32> {
        let before = Instant::now();
        let reason = self.reasons.recv_timeout(patience).ok();
        // Without a connection to the bus nobody sends, and the answer comes at once.
        if reason.is_none() {
            std::thread::sleep(patience.saturating_sub(before.elapsed()));
        }
        reason
    }
}

impl Drop for Failures {
    fn drop(&mut self) {
        // This ends the thread, too.
        if let Some(bus) = self.bus.take() {
            let _ = bus.close();
        }
    }
}

fn section<const N: usize>(entries: [(&str, Value<'_>); N]) -> Section {
    let owned = entries.into_iter().filter_map(|(name, value)| {
        // Only file descriptors cannot be copied.
        Some((name.to_string(), OwnedValue::try_from(value).ok()?))
    });
    owned.collect()
}

fn copy(section: &Section) -> zbus::Result<Section> {
    section.iter().map(|(name, value)| Ok((name.clone(), value.try_clone()?))).collect()
}

fn failure(error: &zbus::Error) -> Failure {
    rde_common::log!("NetworkManager: {error}");
    let name = error_name(error);
    if name.ends_with(".PermissionDenied") || name.ends_with(".AccessDenied") {
        Failure::NotAllowed
    } else if name.ends_with(".InvalidProperty") || name.ends_with(".MissingProperty") {
        // A password that is too short, for example.
        Failure::Password
    } else {
        Failure::Other
    }
}

/// From NM_DEVICE_STATE_REASON.
fn explain(reason: u32) -> Failure {
    match reason {
        // No secrets, and the ways in which the handshake can fail.
        7..=11 => Failure::Password,
        53 => Failure::NotFound,
        _ => Failure::Other,
    }
}

fn absent(error: &zbus::Error) -> Absent {
    let name = error_name(error);
    if name.ends_with(".AccessDenied") { Absent::NotAllowed } else { Absent::NotRunning }
}

fn read_details(path: &str, profile: &Profile) -> Details {
    let none = Section::new();
    let connection = profile.get("connection").unwrap_or(&none);
    let ip = profile.get("ipv4").unwrap_or(&none);
    let list = |name: &str| ip.get(name).and_then(|value| value.try_clone().ok());
    let addresses = list("address-data")
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
        .unwrap_or_default();
    let address =
        addresses.first().map(|a| format!("{}/{}", text(a, "address"), number(a, "prefix")));
    let dns = list("dns-data").and_then(|value| Vec::<String>::try_from(value).ok());
    Details {
        profile: path.into(),
        name: text(connection, "id"),
        automatic: text(ip, "method") != "manual",
        address: address.unwrap_or_default(),
        gateway: text(ip, "gateway"),
        dns: dns.unwrap_or_default().join(", "),
        // Left out as long as it is the usual value.
        autoconnect: !connection.contains_key("autoconnect") || flag(connection, "autoconnect"),
    }
}

fn write_details(details: &Details, profile: &mut Profile) -> zbus::Result<()> {
    let connection = profile.entry("connection".into()).or_default();
    connection.insert("autoconnect".into(), OwnedValue::from(details.autoconnect));
    let ip = profile.entry("ipv4".into()).or_default();
    // The old spellings of the same things would win.
    for name in ["addresses", "address-data", "gateway", "dns", "dns-data", "routes"] {
        ip.remove(name);
    }
    let set = |ip: &mut Section, name: &str, value: Value<'_>| -> zbus::Result<()> {
        ip.insert(name.into(), OwnedValue::try_from(value)?);
        Ok(())
    };
    set(ip, "method", if details.automatic { "auto" } else { "manual" }.into())?;
    if !details.automatic
        && let Some((address, prefix)) = parse_address(&details.address)
    {
        let entry: HashMap<String, Value<'_>> = HashMap::from([
            ("address".to_string(), Value::from(address.to_string())),
            ("prefix".to_string(), Value::from(prefix)),
        ]);
        set(ip, "address-data", Value::from(vec![entry]))?;
        if !details.gateway.is_empty() {
            set(ip, "gateway", details.gateway.as_str().into())?;
        }
    }
    let dns = parse_dns(&details.dns).unwrap_or_default();
    // With servers of one's own the ones of the network are not asked.
    set(ip, "ignore-auto-dns", (!dns.is_empty()).into())?;
    if !dns.is_empty() {
        set(ip, "dns-data", Value::from(dns))?;
    }
    Ok(())
}

/// `192.168.1.20/24`; without the number it is 24.
pub fn parse_address(text: &str) -> Option<(Ipv4Addr, u32)> {
    let (address, prefix) = text.trim().split_once('/').unwrap_or((text.trim(), "24"));
    let prefix = prefix.trim().parse().ok().filter(|p| (1..=32).contains(p))?;
    let address: Ipv4Addr = address.trim().parse().ok()?;
    let usable = !address.is_unspecified() && !address.is_broadcast() && !address.is_multicast();
    usable.then_some((address, prefix))
}

/// Servers with commas or spaces between them.
pub fn parse_dns(text: &str) -> Option<Vec<String>> {
    let words = text.split([',', ' ', ';']).filter(|word| !word.is_empty());
    words.map(|w| w.parse::<std::net::IpAddr>().ok().map(|a| a.to_string())).collect()
}

impl Details {
    pub fn valid(&self) -> bool {
        let gateway = self.gateway.trim();
        parse_dns(&self.dns).is_some()
            && (self.automatic
                || parse_address(&self.address).is_some()
                    && (gateway.is_empty() || gateway.parse::<Ipv4Addr>().is_ok()))
    }
}

/// The thread exists from the first use until the program ends.
pub fn start(event: impl Fn(Event) + Send + 'static) -> Sender<Request> {
    let (sender, requests) = channel();
    std::thread::spawn(move || work(&Requests { receiver: requests }, event));
    sender
}

/// Without the program nobody needs to wait for it.
pub fn installed() -> bool {
    Path::new("/usr/sbin/NetworkManager").exists()
}

/// Calls back when the connection, the devices or the switch for Wi-Fi change, but not
/// for every change of a signal.
pub fn on_change(changed: impl Fn() + Send + 'static) {
    let properties = "org.freedesktop.DBus.Properties";
    watch(
        vec![
            format!(
                "type='signal',sender='{SERVICE}',path='{ROOT}',interface='{properties}',\
                 member='PropertiesChanged'"
            ),
            format!(
                "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',\
                 arg0='{SERVICE}'"
            ),
            format!("type='signal',sender='{SERVICE}',interface='{DEVICE}',member='StateChanged'"),
        ],
        changed,
    );
}

fn work(requests: &Requests<Request>, event: impl Fn(Event)) {
    let mut client = None;
    while let Some(request) = requests.next(|request| matches!(request, Request::Refresh)) {
        if client.is_none() {
            client = Client::new().inspect_err(|e| rde_common::log!("system bus: {e}")).ok();
        }
        let Some(client) = &client else {
            event(Event::State(Err(Absent::NotRunning)));
            continue;
        };
        let look = || event(Event::State(client.state().map_err(|error| absent(&error))));
        let result = match request {
            Request::Refresh => Ok(()),
            Request::Scan => client.scan(),
            Request::Connect { network, password } => {
                event(Event::Connected(client.connect(&network, password, &look)));
                Ok(())
            }
            Request::ConnectHidden { device, name, password } => {
                event(Event::Connected(client.connect_hidden(&device, &name, password, &look)));
                Ok(())
            }
            Request::Disconnect(device) => {
                client.proxy(&device, DEVICE).and_then(|d| d.call("Disconnect", &()))
            }
            Request::Plug { device, profile } => {
                client.activate(profile.as_deref().unwrap_or("/"), &device, "/").map(drop)
            }
            Request::Forget(profile) => client.forget(&profile),
            Request::SwitchWifi(on) => client
                .proxy(ROOT, SERVICE)
                .and_then(|root| root.set_property("WirelessEnabled", on).map_err(Into::into)),
            Request::Read(profile) => {
                client.details(&profile).map(|details| event(Event::Details(details)))
            }
            Request::Save(details) => {
                event(Event::Saved(client.save(&details)));
                Ok(())
            }
        };
        if let Err(error) = result {
            rde_common::log!("NetworkManager: {error}");
        }
        look();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(entries: &[(&str, u32)]) -> Properties {
        entries.iter().map(|(n, v)| (n.to_string(), OwnedValue::from(*v))).collect()
    }

    #[test]
    fn kinds_of_security() {
        let check = |flags, wpa, rsn| {
            security(&numbers(&[("Flags", flags), ("WpaFlags", wpa), ("RsnFlags", rsn)]))
        };
        assert_eq!(check(0, 0, 0), (false, false));
        assert_eq!(check(1, 0, 0), (true, false), "WEP");
        assert_eq!(check(1, 0, 0x188), (true, false), "WPA2");
        assert_eq!(check(1, 0, 0x488), (true, false), "WPA3");
        assert_eq!(check(1, 0, 0x288), (true, true), "802.1X");
        assert_eq!(check(1, 0, 0x888), (false, false), "OWE");
    }

    #[test]
    fn addresses() {
        assert_eq!(parse_address(" 10.0.0.5/8 "), Some((Ipv4Addr::new(10, 0, 0, 5), 8)));
        assert_eq!(parse_address("10.0.0.5"), Some((Ipv4Addr::new(10, 0, 0, 5), 24)));
        for wrong in ["", "10.0.0", "10.0.0.5/0", "10.0.0.5/33", "0.0.0.0/8", "::1/64", "a/24"] {
            assert_eq!(parse_address(wrong), None, "{wrong}");
        }
        assert_eq!(parse_dns("1.1.1.1, 2606:4700::1").unwrap(), ["1.1.1.1", "2606:4700::1"]);
        assert_eq!(parse_dns("").unwrap().len(), 0);
        assert_eq!(parse_dns("dns.example"), None);
    }

    #[test]
    fn details_there_and_back() {
        let mut profile = Profile::from([
            ("connection".into(), section([("id", "Home".into())])),
            (
                "ipv4".into(),
                section([("method", "auto".into()), ("dns", Value::from(vec![1_u32]))]),
            ),
        ]);
        let mut details = read_details("/1", &profile);
        assert!(details.automatic && details.autoconnect && details.valid());
        details = Details {
            automatic: false,
            address: "10.0.0.5/8".into(),
            gateway: "10.0.0.1".into(),
            dns: "1.1.1.1, 9.9.9.9".into(),
            autoconnect: false,
            ..details
        };
        assert!(details.valid());
        write_details(&details, &mut profile).unwrap();
        assert_eq!(read_details("/1", &profile), details);
        assert!(!profile["ipv4"].contains_key("dns"));
        details.automatic = true;
        write_details(&details, &mut profile).unwrap();
        let read = read_details("/1", &profile);
        assert_eq!((read.address.as_str(), read.gateway.as_str()), ("", ""));
        assert!(!Details { gateway: "x".into(), automatic: false, ..details }.valid());
    }
}
