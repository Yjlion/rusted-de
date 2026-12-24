//! BlueZ: switches the adapter, finds devices, pairs and connects them.

use crate::{Objects, Properties, Requests, error_name, flag, number, text, watch};
use std::collections::HashMap;
use std::future::poll_fn;
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};
use std::time::Duration;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, Value};

const SERVICE: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const AGENT: &str = "/io/github/yjlion/RustedDE/BluetoothAgent";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    Headphones,
    Keyboard,
    Mouse,
    Phone,
    Computer,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub paired: bool,
    pub connected: bool,
    /// In percent.
    pub battery: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The adapter in use; the first one if there are several.
    pub adapter: String,
    pub on: bool,
    pub searching: bool,
    /// Others can see this computer.
    pub visible: bool,
    pub name: String,
    pub devices: Vec<Device>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Absent {
    NotRunning,
    NoAdapter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    /// Another number or PIN, or the other side has said no.
    Refused,
    /// Switched off or too far away.
    NotThere,
    Other,
}

/// What pairing wants to know.
#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    /// Is this number on both screens?
    Compare(String),
    /// Type this number on the other device; needs no answer.
    Show(String),
    /// The PIN of the other device.
    Pin,
    /// May it connect at all?
    Allow,
}

#[derive(Debug)]
pub enum Request {
    Refresh,
    Switch(bool),
    /// While it is on, this computer is visible, too.
    Search(bool),
    Pair(String),
    Connect(String),
    Disconnect(String),
    Remove(String),
}

#[derive(Debug)]
pub enum Event {
    State(Result<State, Absent>),
    Ask {
        device: String,
        question: Question,
    },
    /// The question has settled itself.
    AskNoMore,
    Finished {
        device: String,
        result: Result<(), Failure>,
    },
}

/// A place for one answer, for which D-Bus calls wait without holding up others.
#[derive(Clone, Default)]
pub struct Answers(Arc<Mutex<Slot>>);

#[derive(Default)]
struct Slot {
    /// `None` inside means no.
    answer: Option<Option<String>>,
    waker: Option<Waker>,
}

impl Answers {
    /// `None` refuses; for questions without a text any text will do.
    pub fn give(&self, answer: Option<String>) {
        let mut slot = self.0.lock().unwrap();
        slot.answer = Some(answer);
        if let Some(waker) = slot.waker.take() {
            waker.wake();
        }
    }

    async fn wait(&self) -> Option<String> {
        poll_fn(|context| {
            let mut slot = self.0.lock().unwrap();
            match slot.answer.take() {
                Some(answer) => Poll::Ready(answer),
                None => {
                    slot.waker = Some(context.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }

    fn forget(&self) {
        *self.0.lock().unwrap() = Slot::default();
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

type Tell = Arc<dyn Fn(Event) + Send + Sync>;

/// BlueZ calls this while pairing.
struct Agent {
    tell: Tell,
    answers: Answers,
}

impl Agent {
    async fn ask(&self, device: ObjectPath<'_>, question: Question) -> Result<String, AgentError> {
        self.answers.forget();
        (self.tell)(Event::Ask { device: device.to_string(), question });
        let answer = self.answers.wait().await;
        answer.ok_or_else(|| AgentError::Rejected("refused by the user".into()))
    }

    fn show(&self, device: ObjectPath<'_>, text: String) {
        (self.tell)(Event::Ask { device: device.to_string(), question: Question::Show(text) });
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    async fn request_pin_code(&self, device: ObjectPath<'_>) -> Result<String, AgentError> {
        self.ask(device, Question::Pin).await
    }

    fn display_pin_code(&self, device: ObjectPath<'_>, pin_code: String) {
        self.show(device, pin_code);
    }

    async fn request_passkey(&self, device: ObjectPath<'_>) -> Result<u32, AgentError> {
        let text = self.ask(device, Question::Pin).await?;
        text.trim().parse().map_err(|_| AgentError::Rejected("not a number".into()))
    }

    /// Again after every digit that was typed there.
    fn display_passkey(&self, device: ObjectPath<'_>, passkey: u32, _entered: u16) {
        self.show(device, format!("{passkey:06}"));
    }

    async fn request_confirmation(
        &self,
        device: ObjectPath<'_>,
        passkey: u32,
    ) -> Result<(), AgentError> {
        self.ask(device, Question::Compare(format!("{passkey:06}"))).await.map(drop)
    }

    async fn request_authorization(&self, device: ObjectPath<'_>) -> Result<(), AgentError> {
        self.ask(device, Question::Allow).await.map(drop)
    }

    async fn authorize_service(
        &self,
        device: ObjectPath<'_>,
        _uuid: String,
    ) -> Result<(), AgentError> {
        self.ask(device, Question::Allow).await.map(drop)
    }

    fn cancel(&self) {
        self.answers.give(None);
        (self.tell)(Event::AskNoMore);
    }
}

fn kind(icon: &str) -> Kind {
    match icon {
        "audio-headset" | "audio-headphones" | "audio-card" | "multimedia-player" => {
            Kind::Headphones
        }
        "input-keyboard" => Kind::Keyboard,
        "input-mouse" | "input-tablet" | "input-gaming" => Kind::Mouse,
        "phone" => Kind::Phone,
        "computer" => Kind::Computer,
        _ => Kind::Other,
    }
}

fn describe(objects: &Objects) -> Result<State, Absent> {
    let adapters = objects.with(ADAPTER);
    let (adapter, properties) = adapters.first().ok_or(Absent::NoAdapter)?;
    let inside = format!("{adapter}/");
    let mut devices: Vec<(i32, Device)> = objects
        .with(DEVICE)
        .into_iter()
        .filter(|(path, _)| path.starts_with(&inside))
        .filter_map(|(path, properties)| {
            let paired = flag(properties, "Paired");
            // Without a name there is only an address, which helps nobody.
            if !paired && !properties.contains_key("Name") {
                return None;
            }
            let battery = objects.get(path, BATTERY).map(|battery| number(battery, "Percentage"));
            Some((
                signal(properties),
                Device {
                    path: path.into(),
                    name: text(properties, "Alias"),
                    kind: kind(&text(properties, "Icon")),
                    paired,
                    connected: flag(properties, "Connected"),
                    battery,
                },
            ))
        })
        .collect();
    devices.sort_by(|(_, a), (_, b)| {
        let key = |d: &Device| (!d.connected, !d.paired);
        key(a).cmp(&key(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    // Paired ones stay; of the others only those that are there now.
    devices.retain(|(signal, device)| device.paired || *signal != i32::MIN);
    Ok(State {
        adapter: adapter.to_string(),
        on: flag(properties, "Powered"),
        searching: flag(properties, "Discovering"),
        visible: flag(properties, "Discoverable"),
        name: text(properties, "Alias"),
        devices: devices.into_iter().map(|(_, device)| device).collect(),
    })
}

fn signal(properties: &Properties) -> i32 {
    let value = properties.get("RSSI").and_then(|v| i16::try_from(v).ok());
    value.map_or(i32::MIN, i32::from)
}

struct Client {
    bus: Connection,
    agent: bool,
}

impl Client {
    fn new(tell: &Tell, answers: &Answers) -> zbus::Result<Self> {
        let agent = Agent { tell: tell.clone(), answers: answers.clone() };
        let bus = zbus::blocking::connection::Builder::system()?
            .serve_at(AGENT, agent)?
            // Longer than a person may need to compare two numbers.
            .method_timeout(Duration::from_secs(90))
            .build()?;
        Ok(Self { bus, agent: false })
    }

    fn proxy<'a>(&self, path: &'a str, interface: &'a str) -> zbus::Result<Proxy<'a>> {
        Proxy::new(&self.bus, SERVICE, path, interface)
    }

    fn state(&self) -> Result<State, Absent> {
        let objects = Objects::load(&self.bus, SERVICE, "/").map_err(|error| {
            // Without the service this is no news. Under OpenRC, D-Bus tries `/bin/false`.
            let name = error_name(&error);
            if !name.ends_with(".ServiceUnknown") && !name.contains(".Spawn.") {
                rde_common::log!("BlueZ: {error}");
            }
            Absent::NotRunning
        })?;
        describe(&objects)
    }

    fn set(&self, path: &str, interface: &str, name: &str, value: bool) -> zbus::Result<()> {
        Ok(self.proxy(path, interface)?.set_property(name, value)?)
    }

    fn switch(&self, adapter: &str, on: bool) -> zbus::Result<()> {
        if on {
            lift_block();
        }
        self.set(adapter, ADAPTER, "Powered", on)
    }

    fn search(&mut self, adapter: &str, on: bool) -> zbus::Result<()> {
        if on {
            // The other side may begin, too.
            self.register()?;
        }
        let proxy = self.proxy(adapter, ADAPTER)?;
        self.set(adapter, ADAPTER, "Discoverable", on)?;
        if on {
            let filter: HashMap<&str, Value> = HashMap::from([("Transport", "auto".into())]);
            let _: () = proxy.call("SetDiscoveryFilter", &(filter,))?;
            proxy.call("StartDiscovery", &())
        } else {
            proxy.call("StopDiscovery", &())
        }
    }

    /// Only a program that pairs should answer the questions of all devices.
    fn register(&mut self) -> zbus::Result<()> {
        if !self.agent {
            let manager = self.proxy("/org/bluez", "org.bluez.AgentManager1")?;
            let agent = ObjectPath::try_from(AGENT)?;
            let _: () = manager.call("RegisterAgent", &(&agent, "KeyboardDisplay"))?;
            let _: () = manager.call("RequestDefaultAgent", &(&agent,))?;
            self.agent = true;
        }
        Ok(())
    }

    fn pair(&mut self, device: &str) -> zbus::Result<()> {
        self.register()?;
        let proxy = self.proxy(device, DEVICE)?;
        match proxy.call::<_, _, ()>("Pair", &()) {
            Err(error) if !error_name(&error).ends_with(".AlreadyExists") => return Err(error),
            _ => {}
        }
        // Trusted ones may come back by themselves, such as a keyboard after a pause.
        self.set(device, DEVICE, "Trusted", true)?;
        // Not everything that can be paired can be connected.
        if let Err(error) = proxy.call::<_, _, ()>("Connect", &()) {
            rde_common::log!("BlueZ: {error}");
        }
        Ok(())
    }
}

/// The kernel keeps an adapter off that some program has blocked, for example the one for
/// the flight mode. A real switch on the computer still wins.
fn lift_block() {
    // struct rfkill_event: index, type (2 is Bluetooth), operation (3 changes all of the
    // type), soft and hard block.
    let event = [0, 0, 0, 0, 2, 3, 0, 0];
    let written = std::fs::write("/dev/rfkill", event);
    if let Err(error) = written
        && error.kind() != std::io::ErrorKind::NotFound
    {
        rde_common::log!("/dev/rfkill: {error}");
    }
    // The adapter needs a moment to notice.
    std::thread::sleep(Duration::from_millis(200));
}

fn explain(error: &zbus::Error) -> Failure {
    let name = error_name(error);
    let is = |names: &[&str]| names.iter().any(|end| name.ends_with(end));
    if is(&[".AuthenticationFailed", ".AuthenticationRejected", ".AuthenticationCanceled"]) {
        Failure::Refused
    } else if is(&[".ConnectionAttemptFailed", ".AuthenticationTimeout", ".UnknownObject"])
        // This one says why only in words, such as "br-connection-page-timeout".
        || is(&[".Failed"]) && error.to_string().contains("page-timeout")
    {
        Failure::NotThere
    } else {
        Failure::Other
    }
}

/// The thread exists from the first use until the program ends. `Answers` is for the
/// questions of pairing.
pub fn start(event: impl Fn(Event) + Send + Sync + 'static) -> (Sender<Request>, Answers) {
    let (sender, requests) = channel();
    let answers = Answers::default();
    let own = answers.clone();
    std::thread::spawn(move || {
        work(&Requests { receiver: requests }, &(Arc::new(event) as Tell), &own)
    });
    (sender, answers)
}

/// Without the program nobody needs to wait for it.
pub fn installed() -> bool {
    Path::new("/usr/lib/bluetooth/bluetoothd").exists()
}

/// Calls back when an adapter or a device comes, goes or changes.
pub fn on_change(changed: impl Fn() + Send + 'static) {
    let properties = "org.freedesktop.DBus.Properties";
    let manager = "org.freedesktop.DBus.ObjectManager";
    watch(
        vec![
            format!(
                "type='signal',sender='{SERVICE}',interface='{properties}',\
                 member='PropertiesChanged'"
            ),
            format!("type='signal',sender='{SERVICE}',interface='{manager}'"),
            format!(
                "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',\
                 arg0='{SERVICE}'"
            ),
        ],
        changed,
    );
}

fn work(requests: &Requests<Request>, tell: &Tell, answers: &Answers) {
    let mut client = None;
    let mut adapter = String::new();
    while let Some(request) = requests.next(|request| matches!(request, Request::Refresh)) {
        if client.is_none() {
            client = Client::new(tell, answers)
                .inspect_err(|e| rde_common::log!("system bus: {e}"))
                .ok();
        }
        let Some(client) = &mut client else {
            tell(Event::State(Err(Absent::NotRunning)));
            continue;
        };
        if adapter.is_empty() {
            adapter = client.state().map(|state| state.adapter).unwrap_or_default();
        }
        let finish = |device: String, result: zbus::Result<()>| {
            let result = result.map_err(|error| {
                rde_common::log!("BlueZ: {error}");
                explain(&error)
            });
            tell(Event::AskNoMore);
            tell(Event::Finished { device, result });
            Ok(())
        };
        let device = |device: &str, method: &str| -> zbus::Result<()> {
            client.proxy(device, DEVICE)?.call(method, &())
        };
        let result = match request {
            Request::Refresh => Ok(()),
            _ if adapter.is_empty() => Ok(()),
            Request::Switch(on) => client.switch(&adapter, on),
            Request::Search(on) => client.search(&adapter, on),
            Request::Connect(path) => {
                let result = device(&path, "Connect");
                finish(path, result)
            }
            Request::Disconnect(path) => {
                let result = device(&path, "Disconnect");
                finish(path, result)
            }
            Request::Pair(path) => {
                let result = client.pair(&path);
                finish(path, result)
            }
            Request::Remove(path) => client
                .proxy(&adapter, ADAPTER)
                .and_then(|a| a.call("RemoveDevice", &(ObjectPath::try_from(path.as_str())?,))),
        };
        if let Err(error) = result {
            rde_common::log!("BlueZ: {error}");
        }
        let state = client.state();
        if let Err(problem) = &state {
            // A new start of the service knows nothing of our agent.
            client.agent &= *problem != Absent::NotRunning;
            adapter.clear();
        }
        tell(Event::State(state));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::OwnedObjectPath;
    use zbus::zvariant::OwnedValue;

    fn values<const N: usize>(entries: [(&str, Value<'_>); N]) -> Properties {
        entries.into_iter().map(|(n, v)| (n.into(), OwnedValue::try_from(v).unwrap())).collect()
    }

    fn object(
        path: &str,
        interface: &str,
        values: Properties,
    ) -> (OwnedObjectPath, HashMap<String, Properties>) {
        (
            ObjectPath::try_from(path).unwrap().into(),
            HashMap::from([(interface.to_string(), values)]),
        )
    }

    #[test]
    fn devices() {
        assert_eq!(describe(&Objects(HashMap::new())), Err(Absent::NoAdapter));
        let objects = Objects(HashMap::from([
            object("/org/bluez/hci0", ADAPTER, values([("Powered", true.into())])),
            object(
                "/org/bluez/hci0/dev_1",
                DEVICE,
                values([
                    ("Alias", "Zed".into()),
                    ("Name", "Zed".into()),
                    ("Paired", true.into()),
                    ("Connected", true.into()),
                    ("Icon", "audio-headset".into()),
                ]),
            ),
            object(
                "/org/bluez/hci0/dev_2",
                DEVICE,
                values([("Alias", "A".into()), ("Name", "A".into()), ("RSSI", (-60_i16).into())]),
            ),
            // Seen some time ago, and one without a name.
            object("/org/bluez/hci0/dev_3", DEVICE, values([("Name", "Old".into())])),
            object("/org/bluez/hci0/dev_4", DEVICE, values([("RSSI", (-60_i16).into())])),
            // At another adapter.
            object("/org/bluez/hci1/dev_5", DEVICE, values([("Paired", true.into())])),
        ]));
        let state = describe(&objects).unwrap();
        assert!(state.on && !state.searching);
        let names: Vec<_> = state.devices.iter().map(|d| (d.name.as_str(), d.kind)).collect();
        assert_eq!(names, [("Zed", Kind::Headphones), ("A", Kind::Other)]);
    }

    #[test]
    fn an_answer_from_another_thread() {
        let answers = Answers::default();
        let other = answers.clone();
        let thread = std::thread::spawn(move || zbus::block_on(other.wait()));
        std::thread::sleep(Duration::from_millis(50));
        answers.give(Some("123".into()));
        assert_eq!(thread.join().unwrap().as_deref(), Some("123"));
    }
}
