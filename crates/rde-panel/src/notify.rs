//! The `org.freedesktop.Notifications` service and the panel's own D-Bus commands.
//!
//! D-Bus calls arrive on zbus's thread and are handed to the UI thread; ids are
//! assigned here so that `Notify` can answer without waiting for the UI.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use zbus::blocking::{Connection, connection};
use zbus::fdo::RequestNameFlags;
use zbus::zvariant::{OwnedValue, Value};

const PATH: &str = "/org/freedesktop/Notifications";
const NAME: &str = "org.freedesktop.Notifications";
const PANEL_PATH: &str = "/io/github/yjlion/RustedDE/Panel";
const PANEL_NAME: &str = "io.github.yjlion.RustedDE.Panel";

/// Upper bounds for text sent by other programs.
const MAX_SUMMARY: usize = 200;
const MAX_BODY: usize = 2000;
const MAX_ACTIONS: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notification {
    pub id: u32,
    pub app: String,
    pub icon: String,
    pub summary: String,
    pub body: String,
    /// Key and label.
    pub actions: Vec<(String, String)>,
    /// Runs when the notification itself is clicked.
    pub default_action: Option<String>,
    pub critical: bool,
    pub transient: bool,
    /// Milliseconds; `None` stays until dismissed.
    pub timeout: Option<u64>,
    pub picture: Option<Picture>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub enum Request {
    Notify(Notification),
    Close(u32),
    Command(String),
}

/// Reasons from the specification.
pub const EXPIRED: u32 = 1;
pub const DISMISSED: u32 = 2;
pub const CLOSED_BY_CALL: u32 = 3;

struct Server {
    next: AtomicU32,
    send: fn(Request),
}

fn limited(text: &str, length: usize) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n').take(length).collect()
}

/// Shows markup as plain text; we announce that we do not support it, but some
/// programs send it anyway.
fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tag = &rest[start + 1..];
        let known = tag.trim_start_matches('/').starts_with(['b', 'i', 'u', 'a']);
        match tag.find('>') {
            Some(end) if known && end < 300 => rest = &tag[end + 1..],
            _ => {
                out.push('<');
                rest = tag;
            }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&")
}

fn picture(value: &OwnedValue) -> Option<Picture> {
    let Value::Structure(structure) = &**value else { return None };
    let [w, h, stride, _, bits, channels, data] = structure.fields() else { return None };
    let number = |v: &Value| i32::try_from(v).ok().and_then(|n| usize::try_from(n).ok());
    let (w, h, stride) = (number(w)?, number(h)?, number(stride)?);
    let (bits, channels) = (number(bits)?, number(channels)?);
    let Value::Array(data) = data else { return None };
    if bits != 8 || !(3..=4).contains(&channels) || w == 0 || h == 0 || w > 512 || h > 512 {
        return None;
    }
    let bytes: Vec<u8> = data.iter().filter_map(|v| u8::try_from(v).ok()).collect();
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = bytes.get(y * stride..y * stride + w * channels)?;
        for pixel in row.chunks_exact(channels) {
            rgba.extend_from_slice(&pixel[..3]);
            rgba.push(pixel.get(3).copied().unwrap_or(255));
        }
    }
    Some(Picture { width: w as u32, height: h as u32, rgba })
}

#[allow(clippy::too_many_arguments)]
fn build(
    id: u32,
    app: &str,
    icon: &str,
    summary: &str,
    body: &str,
    actions: &[String],
    hints: &HashMap<String, OwnedValue>,
    timeout: i32,
) -> Notification {
    let flag = |name: &str| hints.get(name).is_some_and(|v| bool::try_from(v).unwrap_or(false));
    let text =
        |name: &str| hints.get(name).and_then(|v| <&str>::try_from(v).ok()).map(String::from);
    let critical = hints.get("urgency").and_then(|v| u8::try_from(v).ok()) == Some(2);
    let mut buttons: Vec<_> = actions
        .as_chunks()
        .0
        .iter()
        .map(|[key, label]| (key.clone(), limited(label, 40)))
        .collect();
    let default_action =
        buttons.iter().position(|(key, _)| key == "default").map(|i| buttons.remove(i).0);
    buttons.truncate(MAX_ACTIONS);
    Notification {
        id,
        app: limited(app, 60),
        icon: text("image-path").unwrap_or_else(|| icon.into()),
        summary: limited(summary, MAX_SUMMARY),
        body: limited(&strip_markup(body), MAX_BODY),
        actions: buttons,
        default_action,
        critical,
        transient: flag("transient"),
        timeout: match timeout {
            0 => None,
            _ if critical => None,
            t if t > 0 => Some(t as u64),
            _ => Some(6000),
        },
        picture: ["image-data", "image_data", "icon_data"]
            .iter()
            .find_map(|name| hints.get(*name))
            .and_then(picture),
    }
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = match replaces_id {
            0 => loop {
                // Zero is not a valid id, also after wrapping around.
                let id = self.next.fetch_add(1, Ordering::Relaxed);
                if id != 0 {
                    break id;
                }
            },
            id => id,
        };
        (self.send)(Request::Notify(build(
            id,
            app_name,
            app_icon,
            summary,
            body,
            &actions,
            &hints,
            expire_timeout,
        )));
        id
    }

    fn close_notification(&self, id: u32) {
        (self.send)(Request::Close(id));
    }

    fn get_capabilities(&self) -> Vec<&str> {
        vec!["actions", "body", "icon-static", "persistence"]
    }

    fn get_server_information(&self) -> (&str, &str, &str, &str) {
        ("Rusted DE", "Rusted DE", env!("CARGO_PKG_VERSION"), "1.2")
    }
}

struct Commands {
    send: fn(Request),
}

#[zbus::interface(name = "io.github.yjlion.RustedDE.Panel")]
impl Commands {
    fn run(&self, command: String) {
        (self.send)(Request::Command(command));
    }
}

/// Claims both names. Fails if another panel is already running.
pub fn serve(send: fn(Request)) -> zbus::Result<Connection> {
    let connection = connection::Builder::session()?
        .serve_at(PATH, Server { next: AtomicU32::new(1), send })?
        .serve_at(PANEL_PATH, Commands { send })?
        .build()?;
    connection.request_name_with_flags(PANEL_NAME, RequestNameFlags::DoNotQueue.into())?;
    // Another notification daemon may be installed; the panel is still useful then.
    if let Err(error) =
        connection.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into())
    {
        rde_common::log!("notifications are handled by another program: {error}");
    }
    Ok(connection)
}

/// Sends a command to the running panel.
pub fn call(command: &str) -> zbus::Result<()> {
    Connection::session()?.call_method(
        Some(PANEL_NAME),
        PANEL_PATH,
        Some(PANEL_NAME),
        "Run",
        &(command,),
    )?;
    Ok(())
}

pub fn emit_closed(connection: &Connection, id: u32, reason: u32) {
    emit(connection, "NotificationClosed", &(id, reason));
}

pub fn emit_action(connection: &Connection, id: u32, key: &str) {
    emit(connection, "ActionInvoked", &(id, key));
}

fn emit<B>(connection: &Connection, signal: &str, body: &B)
where
    B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType,
{
    if let Err(error) = connection.emit_signal(None::<&str>, PATH, NAME, signal, body) {
        rde_common::log!("{signal}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(actions: &[&str], hints: &[(&str, Value)], timeout: i32) -> Notification {
        let actions: Vec<_> = actions.iter().map(|s| s.to_string()).collect();
        let hints = hints.iter().map(|(k, v)| (k.to_string(), v.try_to_owned().unwrap())).collect();
        build(
            7,
            "app",
            "icon",
            "Title\u{7}",
            "<b>bold</b> 1 < 2 &amp; 3",
            &actions,
            &hints,
            timeout,
        )
    }

    #[test]
    fn text_is_cleaned() {
        let n = note(&[], &[], -1);
        assert_eq!(n.summary, "Title");
        assert_eq!(n.body, "bold 1 < 2 & 3");
        assert_eq!(n.timeout, Some(6000));
    }

    #[test]
    fn actions_and_urgency() {
        let n = note(&["default", "Open", "x", "Extra", "odd"], &[("urgency", Value::U8(2))], 500);
        assert_eq!(n.default_action.as_deref(), Some("default"));
        assert_eq!(n.actions, [("x".to_string(), "Extra".to_string())]);
        assert!(n.critical && n.timeout.is_none());
    }

    #[test]
    fn picture_with_wrong_size_is_ignored() {
        let image = |data: Vec<u8>| {
            Value::from((1i32, 2i32, 4i32, false, 8i32, 3i32, data)).try_to_owned().unwrap()
        };
        let good = picture(&image(vec![1, 2, 3, 0, 4, 5, 6])).unwrap();
        assert_eq!(good.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(picture(&image(vec![1, 2, 3])), None);
    }
}
