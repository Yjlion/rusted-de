//! Removable drives through udisks2, if it is installed. The service is started
//! by D-Bus when we first ask.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use zbus::MatchRule;
use zbus::blocking::fdo::ObjectManagerProxy;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const NAME: &str = "org.freedesktop.UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub object: String,
    pub label: String,
    pub mounted_at: Option<PathBuf>,
}

type Properties = HashMap<String, OwnedValue>;

fn text(properties: &Properties, name: &str) -> String {
    properties.get(name).and_then(|v| <&str>::try_from(v).ok()).unwrap_or_default().into()
}

fn flag(properties: &Properties, name: &str) -> bool {
    properties.get(name).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

/// The first of the NUL-terminated mount points.
fn mount_point(value: &OwnedValue) -> Option<PathBuf> {
    let Value::Array(points) = &**value else { return None };
    let Value::Array(bytes) = points.iter().next()? else { return None };
    let mut bytes: Vec<u8> = bytes.iter().filter_map(|b| u8::try_from(b).ok()).collect();
    if bytes.last() == Some(&0) {
        bytes.pop();
    }
    Some(OsString::from_vec(bytes).into())
}

pub fn list() -> zbus::Result<Vec<Drive>> {
    let connection = Connection::system()?;
    let manager = ObjectManagerProxy::new(&connection, NAME, "/org/freedesktop/UDisks2")?;
    let objects = manager.get_managed_objects()?;
    let interfaces: HashMap<String, HashMap<String, Properties>> = objects
        .into_iter()
        .map(|(path, interfaces)| {
            let interfaces =
                interfaces.into_iter().map(|(name, p)| (name.to_string(), p)).collect();
            (path.to_string(), interfaces)
        })
        .collect();
    let mut drives = Vec::new();
    for (object, own) in &interfaces {
        let (Some(block), Some(filesystem)) = (own.get(BLOCK), own.get(FILESYSTEM)) else {
            continue;
        };
        let drive = block
            .get("Drive")
            .and_then(|v| OwnedObjectPath::try_from(v.try_clone().ok()?).ok())
            .and_then(|path| interfaces.get(path.as_str())?.get(DRIVE));
        let Some(drive) = drive else { continue };
        if flag(block, "HintIgnore") || !(flag(drive, "Removable") || flag(drive, "Ejectable")) {
            continue;
        }
        let label = [text(block, "IdLabel"), text(drive, "Model"), text(block, "IdUUID")]
            .into_iter()
            .find(|label| !label.is_empty())
            .unwrap_or_default();
        drives.push(Drive {
            object: object.clone(),
            label,
            mounted_at: filesystem.get("MountPoints").and_then(mount_point),
        });
    }
    drives.sort_by(|a, b| a.object.cmp(&b.object));
    Ok(drives)
}

fn call(object: &str, method: &str) -> zbus::Result<zbus::Message> {
    let options: HashMap<&str, Value> = HashMap::new();
    Connection::system()?.call_method(Some(NAME), object, Some(FILESYSTEM), method, &(options,))
}

pub fn mount(object: &str) -> zbus::Result<PathBuf> {
    let path: String = call(object, "Mount")?.body().deserialize()?;
    Ok(path.into())
}

pub fn unmount(object: &str) -> zbus::Result<()> {
    call(object, "Unmount").map(drop)
}

/// Reports the drives now and after every change, from a sleeping thread.
/// Ends quietly if udisks2 is not installed.
pub fn watch(changed: impl Fn(Vec<Drive>) + Send + 'static) {
    let run = move || -> zbus::Result<()> {
        let mut known = list()?;
        changed(known.clone());
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(NAME)?
            .path_namespace("/org/freedesktop/UDisks2")?
            .build();
        let signals = MessageIterator::for_match_rule(rule, &Connection::system()?, Some(64))?;
        for signal in signals {
            signal?;
            // The service may just have stopped; it restarts on the next call.
            let Ok(now) = list() else { continue };
            if now != known {
                known = now;
                changed(known.clone());
            }
        }
        Ok(())
    };
    let _ = std::thread::Builder::new().stack_size(256 * 1024).spawn(run);
}
