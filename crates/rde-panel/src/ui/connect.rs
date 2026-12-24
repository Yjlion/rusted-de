//! The buttons for the network and Bluetooth. As long as their popups are closed they only
//! sleep until the services report a change.

use super::*;
use rde_connect::bluetooth;
use rde_connect::network::{self, Absent, Event, Failure, Link, Request, State};
use slint::{Model, TimerMode, Weak};
use std::sync::mpsc::Sender;

#[derive(Default)]
pub struct Network {
    requests: RefCell<Option<Sender<Request>>>,
    state: RefCell<Option<State>>,
    popup: RefCell<Option<Weak<NetworkPopup>>>,
    /// Runs while the popup is open.
    timer: Timer,
}

impl Network {
    pub fn closed(&self) {
        self.timer.stop();
        *self.popup.borrow_mut() = None;
    }

    fn popup(&self) -> Option<NetworkPopup> {
        self.popup.borrow().as_ref().and_then(Weak::upgrade)
    }

    fn ask(&self, request: Request) {
        if let Some(requests) = &*self.requests.borrow() {
            let _ = requests.send(request);
        }
    }

    /// Does nothing on computers without NetworkManager.
    fn start(&self) {
        if self.requests.borrow().is_some() || !network::installed() {
            return;
        }
        let requests = network::start(|event| {
            on_ui_thread(|panel| match event {
                Event::State(state) => panel.set_network(state),
                Event::Connected(result) => panel.network.connected(result),
                Event::Details(_) | Event::Saved(_) => {}
            })
        });
        let _ = requests.send(Request::Refresh);
        let changes = requests.clone();
        network::on_change(move || {
            let _ = changes.send(Request::Refresh);
        });
        *self.requests.borrow_mut() = Some(requests);
    }

    fn connected(&self, result: Result<(), Failure>) {
        let Some(popup) = self.popup() else { return };
        popup.set_connecting("".into());
        popup.set_failed(match result {
            Ok(()) => ConnectFailed::None,
            Err(Failure::Password) => ConnectFailed::Password,
            Err(Failure::NotFound) => ConnectFailed::NotFound,
            Err(Failure::NotAllowed) => ConnectFailed::NotAllowed,
            Err(Failure::Other) => ConnectFailed::Other,
        });
    }

    fn fill(&self, popup: &NetworkPopup) {
        let state = self.state.borrow();
        let Some(state) = &*state else { return };
        let cables = state.wires.iter().map(|wire| Cable {
            name: wire.name.as_str().into(),
            plugged: wire.plugged,
            connected: wire.connected,
            address: wire.address.as_str().into(),
        });
        popup.set_cables(ModelRc::new(VecModel::from_iter(cables)));
        popup.set_has_wifi(state.has_wifi);
        popup.set_wifi_blocked(state.wifi_blocked);
        if popup.get_wifi_switch().row_data(0) != Some(state.wifi_on) {
            popup.set_wifi_switch(ModelRc::new(VecModel::from(vec![state.wifi_on])));
        }
        let rows: Vec<_> = state
            .networks
            .iter()
            .map(|network| super::Network {
                name: network.name.as_str().into(),
                secured: network.secured,
                enterprise: network.enterprise,
                connected: network.connected,
                known: network.profile.is_some(),
                strength: network.strength,
            })
            .collect();
        // New rows would throw away a password being typed.
        let old = popup.get_networks();
        let same = old.row_count() == rows.len()
            && old.iter().zip(&rows).all(|(old, new)| old.name == new.name);
        if same {
            rows.into_iter().enumerate().for_each(|(i, row)| old.set_row_data(i, row));
        } else {
            popup.set_networks(ModelRc::new(VecModel::from(rows)));
        }
    }
}

impl Panel {
    pub(super) fn show_connection(&self) {
        let wanted = self.config.borrow().panel.network_button;
        if wanted {
            self.network.start();
        }
        let link = self.network.state.borrow().as_ref().map(|state| state.link);
        let (connection, signal) = match link.filter(|_| wanted) {
            None => (NetworkLink::Hidden, 0),
            Some(Link::None) => (NetworkLink::None, 0),
            Some(Link::Connecting) => (NetworkLink::Connecting, 0),
            Some(Link::Wired) => (NetworkLink::Wired, 0),
            Some(Link::Wifi(strength)) => (NetworkLink::Wifi, strength),
        };
        self.with_bar(|bar| {
            bar.set_connection(connection);
            bar.set_signal(signal);
        });
    }

    fn set_network(&self, state: Result<State, Absent>) {
        *self.network.state.borrow_mut() = state.ok();
        self.show_connection();
        if let Some(popup) = self.network.popup() {
            self.network.fill(&popup);
        }
    }

    pub(super) fn toggle_network(&self, x: f32) {
        if self.close_if("network") {
            return;
        }
        let config = self.config.borrow().clone();
        let options = self.popup_options(false, Some(x), config.appearance.font_size * 24);
        let popup = match rde_layer::create(options, NetworkPopup::new) {
            Ok(popup) => popup,
            Err(error) => return log!("network: {error}"),
        };
        apply_theme!(&popup, Theme, &config);
        popup.on_settings(|| later(|p| p.open_settings("network")));
        popup.on_dismissed(|| later(|p| p.close_popup()));
        popup.on_switch_wifi(|on| later(move |p| p.network.ask(Request::SwitchWifi(on))));
        let network = |panel: &Panel, index: i32| {
            let state = panel.network.state.borrow();
            state.as_ref().and_then(|state| state.networks.get(index as usize).cloned())
        };
        popup.on_disconnect(move |index| {
            later(move |panel| {
                if let Some(network) = network(&panel, index) {
                    panel.network.ask(Request::Disconnect(network.device));
                }
            })
        });
        popup.on_connect(move |index, password| {
            later(move |panel| {
                let (Some(network), Some(popup)) = (network(&panel, index), panel.network.popup())
                else {
                    return;
                };
                popup.set_connecting(network.name.as_str().into());
                popup.set_failed(ConnectFailed::None);
                panel.network.ask(Request::Connect { network, password: password.into() });
            })
        });
        self.network.fill(&popup);
        let weak = popup.as_weak();
        self.open("network", popup);
        *self.network.popup.borrow_mut() = Some(weak);
        self.network.ask(Request::Scan);
        self.network.timer.start(TimerMode::Repeated, Duration::from_secs(4), || {
            let Some(panel) = panel() else { return };
            // They would pile up behind a connection attempt.
            if panel.network.popup().is_some_and(|popup| popup.get_connecting().is_empty()) {
                panel.network.ask(Request::Refresh);
            }
        });
    }
}

#[derive(Default)]
pub struct Bluetooth {
    requests: RefCell<Option<Sender<bluetooth::Request>>>,
    /// Without an adapter there is none.
    state: RefCell<Option<bluetooth::State>>,
    popup: RefCell<Option<Weak<BluetoothPopup>>>,
}

impl Bluetooth {
    pub fn closed(&self) {
        *self.popup.borrow_mut() = None;
    }

    fn popup(&self) -> Option<BluetoothPopup> {
        self.popup.borrow().as_ref().and_then(Weak::upgrade)
    }

    fn ask(&self, request: bluetooth::Request) {
        if let Some(requests) = &*self.requests.borrow() {
            let _ = requests.send(request);
        }
    }

    /// Does nothing on computers without BlueZ. Pairing is the business of the settings.
    fn start(&self) {
        if self.requests.borrow().is_some() || !bluetooth::installed() {
            return;
        }
        let (requests, _) = bluetooth::start(|event| {
            on_ui_thread(|panel| match event {
                bluetooth::Event::State(state) => panel.set_bluetooth(state.ok()),
                bluetooth::Event::Finished { device, result } => {
                    panel.bluetooth.finished(&device, result.is_ok());
                }
                bluetooth::Event::Ask { .. } | bluetooth::Event::AskNoMore => {}
            })
        });
        let _ = requests.send(bluetooth::Request::Refresh);
        let changes = requests.clone();
        bluetooth::on_change(move || {
            let _ = changes.send(bluetooth::Request::Refresh);
        });
        *self.requests.borrow_mut() = Some(requests);
    }

    fn finished(&self, device: &str, worked: bool) {
        let Some(popup) = self.popup() else { return };
        popup.set_busy("".into());
        let state = self.state.borrow();
        let known = state.iter().flat_map(|state| &state.devices).find(|d| d.path == device);
        let name = known.filter(|_| !worked).map(|device| device.name.as_str());
        popup.set_failed(name.unwrap_or_default().into());
    }

    fn fill(&self, popup: &BluetoothPopup) {
        let state = self.state.borrow();
        let Some(state) = &*state else { return };
        if popup.get_bluetooth_switch().row_data(0) != Some(state.on) {
            popup.set_bluetooth_switch(ModelRc::new(VecModel::from(vec![state.on])));
        }
        let devices = state.devices.iter().filter(|device| device.paired);
        let rows = devices.map(|device| BluetoothDevice {
            path: device.path.as_str().into(),
            name: device.name.as_str().into(),
            kind: match device.kind {
                bluetooth::Kind::Headphones => DeviceKind::Headphones,
                bluetooth::Kind::Keyboard => DeviceKind::Keyboard,
                bluetooth::Kind::Mouse => DeviceKind::Mouse,
                bluetooth::Kind::Phone => DeviceKind::Phone,
                bluetooth::Kind::Computer => DeviceKind::Computer,
                bluetooth::Kind::Other => DeviceKind::Other,
            },
            paired: true,
            connected: device.connected,
            battery: device.battery.map_or(-1, |percent| percent as i32),
        });
        popup.set_devices(ModelRc::new(VecModel::from_iter(rows)));
    }
}

impl Panel {
    pub(super) fn show_bluetooth(&self) {
        let wanted = self.config.borrow().panel.bluetooth_button;
        if wanted {
            self.bluetooth.start();
        }
        let on = self.bluetooth.state.borrow().as_ref().map(|state| state.on);
        self.with_bar(|bar| {
            bar.set_has_bluetooth(wanted && on.is_some());
            bar.set_bluetooth_on(on == Some(true));
        });
    }

    fn set_bluetooth(&self, state: Option<bluetooth::State>) {
        // A search in the settings makes many changes that are not to be seen here.
        if *self.bluetooth.state.borrow() == state {
            return;
        }
        *self.bluetooth.state.borrow_mut() = state;
        self.show_bluetooth();
        if let Some(popup) = self.bluetooth.popup() {
            self.bluetooth.fill(&popup);
        }
    }

    pub(super) fn toggle_bluetooth(&self, x: f32) {
        if self.close_if("bluetooth") {
            return;
        }
        let config = self.config.borrow().clone();
        let options = self.popup_options(false, Some(x), config.appearance.font_size * 22);
        let popup = match rde_layer::create(options, BluetoothPopup::new) {
            Ok(popup) => popup,
            Err(error) => return log!("bluetooth: {error}"),
        };
        apply_theme!(&popup, Theme, &config);
        popup.on_settings(|| later(|p| p.open_settings("bluetooth")));
        popup.on_dismissed(|| later(|p| p.close_popup()));
        popup.on_switch_bluetooth(|on| {
            later(move |p| p.bluetooth.ask(bluetooth::Request::Switch(on)))
        });
        popup.on_connect(|path, on| {
            later(move |panel| {
                if let Some(popup) = panel.bluetooth.popup() {
                    popup.set_busy(path.clone());
                    popup.set_failed("".into());
                }
                let path = path.into();
                panel.bluetooth.ask(if on {
                    bluetooth::Request::Connect(path)
                } else {
                    bluetooth::Request::Disconnect(path)
                });
            })
        });
        self.bluetooth.fill(&popup);
        let weak = popup.as_weak();
        self.open("bluetooth", popup);
        *self.bluetooth.popup.borrow_mut() = Some(weak);
    }
}
