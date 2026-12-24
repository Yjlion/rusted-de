"""As much of NetworkManager as rde-connect asks for, for tests without a radio.

The password "wrong password" is wrong, everything else is right.
"""

import dbus
import dbusmock
from dbusmock import get_object

BUS_NAME = "org.freedesktop.NetworkManager"
MAIN_OBJ = "/org/freedesktop"
MAIN_IFACE = "org.freedesktop.NetworkManager.Nothing"
SYSTEM_BUS = True
IS_OBJECT_MANAGER = True

NM = "org.freedesktop.NetworkManager"
ROOT = "/org/freedesktop/NetworkManager"
DEVICE = f"{NM}.Device"
ACTIVE = f"{NM}.Connection.Active"
PROFILE = f"{NM}.Settings.Connection"
CABLE, RADIO = f"{ROOT}/Devices/1", f"{ROOT}/Devices/2"
NOTHING = dbus.ObjectPath("/")

counter = 10
profiles = {}
main = None


def call(name):
    return f"import dbusmock; ret = dbusmock.networkmanager[{name!r}](self, *args)"


def number():
    global counter
    counter += 1
    return counter


def change(thing, interface, new):
    thing.props[interface].update(new)
    changed = [interface, dbus.Dictionary(new, signature="sv"), dbus.Array([], signature="s")]
    thing.EmitSignal("org.freedesktop.DBus.Properties", "PropertiesChanged", "sa{sv}as", changed)


def paths(items):
    return dbus.Array([dbus.ObjectPath(item) for item in items], signature="o")


def add_profile(settings):
    path = f"{ROOT}/Settings/{number()}"
    profiles[path] = settings
    main.AddObject(path, PROFILE, {"Unsaved": False}, [
        ("GetSettings", "", "a{sa{sv}}", call("settings")),
        ("Update", "a{sa{sv}}", "", call("update")),
        ("Delete", "", "", call("delete")),
    ])
    return path


def settings(profile):
    known = profiles[profile.path]
    return dbus.Dictionary({
        name: dbus.Dictionary({k: v for k, v in section.items() if k != "psk"}, signature="sv")
        for name, section in known.items()
    }, signature="sa{sv}")


def update(profile, new):
    profiles[profile.path] = new


def delete(profile):
    device = get_object(RADIO)
    active = device.Get(DEVICE, "ActiveConnection")
    if active != "/" and get_object(active).Get(ACTIVE, "Connection") == profile.path:
        disconnect(device)
    del profiles[profile.path]
    main.RemoveObject(profile.path)


def move(device, state, reason=0):
    old = device.Get(DEVICE, "State")
    change(device, DEVICE, {
        "State": dbus.UInt32(state),
        "StateReason": dbus.Struct((dbus.UInt32(state), dbus.UInt32(reason))),
    })
    device.EmitSignal(DEVICE, "StateChanged", "uuu", [state, old, reason])


def disconnect(device):
    change(device, DEVICE, {"ActiveConnection": NOTHING})
    if device.path == RADIO:
        change(device, f"{DEVICE}.Wireless", {"ActiveAccessPoint": NOTHING})
    move(device, 30)


def activate(_root, profile, device, point):
    device = get_object(device)
    if profile == "/":
        profile = device.Get(DEVICE, "AvailableConnections")[0]
    active = f"{ROOT}/ActiveConnection/{number()}"
    psk = profiles[profile].get("802-11-wireless-security", {}).get("psk")
    works = psk != "wrong password"
    main.AddObject(active, ACTIVE, {
        "Connection": dbus.ObjectPath(profile),
        "Devices": paths([device.path]),
        "State": dbus.UInt32(2 if works else 4),
    }, [])
    if not works:
        # The real one does not stay in this state, either.
        move(device, 120, 7)
        move(device, 30)
        return active
    change(device, DEVICE, {"ActiveConnection": dbus.ObjectPath(active)})
    if device.path == RADIO:
        change(device, f"{DEVICE}.Wireless", {"ActiveAccessPoint": dbus.ObjectPath(point)})
    move(device, 100)
    return active


def add_and_activate(root, settings, device, point):
    if point != "/":
        ssid = get_object(point).Get(f"{NM}.AccessPoint", "Ssid")
        settings["802-11-wireless"] = dbus.Dictionary({"ssid": ssid}, signature="sv")
        name = bytes(ssid).decode()
        settings["connection"] = dbus.Dictionary({"id": name}, signature="sv")
    settings["ipv4"] = dbus.Dictionary({"method": "auto"}, signature="sv")
    profile = add_profile(settings)
    return profile, activate(root, profile, device, point)


def load(mock, _parameters):
    global main
    main = mock
    # The code of a method is a text and cannot see this file.
    dbusmock.networkmanager = globals()
    mock.AddObject(ROOT, NM, {
        "WirelessEnabled": True,
        "WirelessHardwareEnabled": True,
    }, [
        ("ActivateConnection", "ooo", "o", call("activate")),
        ("AddAndActivateConnection", "a{sa{sv}}oo", "oo", call("add_and_activate")),
    ])
    points = []
    for index, (name, strength, flags, rsn) in enumerate([
        ("Home", 82, 1, 0x188), ("Home", 40, 1, 0x188), ("Café Rouge", 64, 0, 0),
        ("Neighbour-5G", 35, 1, 0x488), ("Company", 50, 1, 0x288), ("Attic", 12, 1, 0x188),
        ("", 70, 1, 0x188),
    ]):
        points.append(f"{ROOT}/AccessPoint/{index + 1}")
        mock.AddObject(points[-1], f"{NM}.AccessPoint", {
            "Ssid": dbus.ByteArray(name.encode()),
            "Strength": dbus.Byte(strength),
            "Flags": dbus.UInt32(flags),
            "WpaFlags": dbus.UInt32(0),
            "RsnFlags": dbus.UInt32(rsn),
        }, [])
    wired = add_profile({
        "connection": dbus.Dictionary({"id": "Wired connection 1"}, signature="sv"),
        "ipv4": dbus.Dictionary({"method": "auto"}, signature="sv"),
    })
    add_profile({
        "connection": dbus.Dictionary({"id": "Attic"}, signature="sv"),
        "802-11-wireless": dbus.Dictionary({"ssid": dbus.ByteArray(b"Attic")}, signature="sv"),
        "ipv4": dbus.Dictionary({"method": "auto"}, signature="sv"),
    })
    mock.AddObject(f"{ROOT}/IP4Config/1", f"{NM}.IP4Config", {
        "AddressData": dbus.Array(
            [dbus.Dictionary({"address": "192.168.1.20", "prefix": dbus.UInt32(24)}, signature="sv")],
            signature="a{sv}",
        ),
    }, [])
    for path, name, kind in [(CABLE, "eth0", 1), (RADIO, "wlan0", 2)]:
        mock.AddObject(path, DEVICE, {
            "Interface": name,
            "DeviceType": dbus.UInt32(kind),
            "State": dbus.UInt32(30),
            "StateReason": dbus.Struct((dbus.UInt32(30), dbus.UInt32(0))),
            "ActiveConnection": NOTHING,
            "Ip4Config": dbus.ObjectPath(f"{ROOT}/IP4Config/1" if kind == 1 else "/"),
            "AvailableConnections": paths([wired] if kind == 1 else []),
        }, [("Disconnect", "", "", call("disconnect"))])
    get_object(CABLE).AddProperties(f"{DEVICE}.Wired", {"Carrier": True})
    radio = get_object(RADIO)
    radio.AddProperties(f"{DEVICE}.Wireless", {
        "AccessPoints": paths(points),
        "ActiveAccessPoint": NOTHING,
    })
    radio.AddMethod(f"{DEVICE}.Wireless", "RequestScan", "a{sv}", "", "")
    activate(None, wired, CABLE, "/")
