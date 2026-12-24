"""As much of BlueZ as rde-connect asks for, for tests without a radio.

Pairing compares a number with the phone and wants the PIN 1234 for the headset. The mouse
is never there.
"""

import dbus
import dbusmock
from dbusmock import get_object

BUS_NAME = "org.bluez"
MAIN_OBJ = "/"
MAIN_IFACE = "org.bluez.Nothing"
SYSTEM_BUS = True
IS_OBJECT_MANAGER = True

ADAPTER, DEVICE = "org.bluez.Adapter1", "org.bluez.Device1"
HCI = "/org/bluez/hci0"
main = None
agent = None
phone, headset, keyboard, mouse = (f"{HCI}/dev_{n}" for n in (1, 2, 3, 4))


def call(name):
    return f"import dbusmock; ret = dbusmock.bluez[{name!r}](self, *args)"


def change(thing, interface, new):
    thing.props[interface].update(new)
    changed = [interface, dbus.Dictionary(new, signature="sv"), dbus.Array([], signature="s")]
    thing.EmitSignal("org.freedesktop.DBus.Properties", "PropertiesChanged", "sa{sv}as", changed)


def register(manager, path, _capability):
    global agent
    # The sender is not known to these methods, so the first program with an agent counts.
    agent = path


def discover(adapter):
    change(adapter, ADAPTER, {"Discovering": True})
    for path in (phone, headset):
        change(get_object(path), DEVICE, {"RSSI": dbus.Int16(-60)})


def stop(adapter):
    change(adapter, ADAPTER, {"Discovering": False})


def connect(device):
    if device.path == mouse:
        raise dbus.exceptions.DBusException(
            "br-connection-page-timeout", name="org.bluez.Error.Failed")
    change(device, DEVICE, {"Connected": True})


def disconnect(device):
    change(device, DEVICE, {"Connected": False})


def ask(method, signature, arguments):
    bus = main.connection
    try:
        return bus.call_blocking(
            owner(bus), agent, "org.bluez.Agent1", method, signature, arguments, timeout=60)
    except dbus.exceptions.DBusException as error:
        raise dbus.exceptions.DBusException(
            "refused", name="org.bluez.Error.AuthenticationRejected") from error


def owner(bus):
    """Which connection has the agent: the sender of a call is not known here."""
    for name in bus.list_names():
        if not name.startswith(":") or name == bus.get_unique_name():
            continue
        try:
            found = bus.call_blocking(
                name, agent, "org.freedesktop.DBus.Introspectable", "Introspect", "", (),
                timeout=0.3)
        except dbus.exceptions.DBusException:
            continue
        if "org.bluez.Agent1" in found:
            return name
    raise dbus.exceptions.DBusException("no agent", name="org.bluez.Error.AuthenticationFailed")


def pair(device):
    path = dbus.ObjectPath(device.path)
    if device.path == phone:
        ask("RequestConfirmation", "ou", (path, dbus.UInt32(42042)))
    elif ask("RequestPinCode", "o", (path,)) != "1234":
        raise dbus.exceptions.DBusException(
            "wrong", name="org.bluez.Error.AuthenticationFailed")
    change(device, DEVICE, {"Paired": True})


def remove(_adapter, path):
    main.RemoveObject(path)


def load(mock, _parameters):
    global main
    main = mock
    dbusmock.bluez = globals()
    mock.AddObject("/org/bluez", "org.bluez.AgentManager1", {}, [
        ("RegisterAgent", "os", "", call("register")),
        ("RequestDefaultAgent", "o", "", ""),
    ])
    mock.AddObject(HCI, ADAPTER, {
        "Alias": "live", "Powered": True, "Discovering": False, "Discoverable": False,
    }, [
        ("SetDiscoveryFilter", "a{sv}", "", ""),
        ("StartDiscovery", "", "", call("discover")),
        ("StopDiscovery", "", "", call("stop")),
        ("RemoveDevice", "o", "", call("remove")),
    ])
    for path, name, icon, paired, connected in [
        (phone, "Telephone", "phone", False, False),
        (headset, "Headset", "audio-headset", False, False),
        (keyboard, "Keyboard K380", "input-keyboard", True, True),
        (mouse, "Travel mouse", "input-mouse", True, False),
    ]:
        mock.AddObject(path, DEVICE, {
            "Name": name, "Alias": name, "Icon": icon, "Paired": paired,
            "Connected": connected, "Trusted": paired,
        }, [
            ("Connect", "", "", call("connect")),
            ("Disconnect", "", "", call("disconnect")),
            ("Pair", "", "", call("pair")),
        ])
    get_object(keyboard).AddProperties("org.bluez.Battery1", {"Percentage": dbus.Byte(70)})
