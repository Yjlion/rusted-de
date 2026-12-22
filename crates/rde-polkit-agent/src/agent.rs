//! Registers with polkitd and starts one dialog per request.

use crate::dialog::Request;
use futures_channel::oneshot;
use rde_common::{Config, locale, log};
use rustix::process::{Pid, Signal, kill_process};
use std::collections::HashMap;
use std::error::Error;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use zbus::blocking::{Connection, connection, fdo::DBusProxy};
use zbus::zvariant::{OwnedValue, Value};

const PATH: &str = "/io/github/yjlion/RustedDE/PolkitAgent";
const POLKIT: &str = "org.freedesktop.PolicyKit1";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    Cancelled(String),
}

struct Agent {
    /// Dialog process for each cookie.
    running: Mutex<HashMap<String, u32>>,
}

/// Only polkitd may open password dialogs.
async fn check_sender(
    connection: &zbus::Connection,
    header: &zbus::message::Header<'_>,
) -> Result<(), AgentError> {
    let proxy = zbus::fdo::DBusProxy::new(connection).await?;
    let owner = proxy.get_name_owner(POLKIT.try_into().map_err(zbus::Error::from)?).await;
    match (owner, header.sender()) {
        (Ok(owner), Some(sender)) if owner.as_str() == sender.as_str() => Ok(()),
        _ => Err(AgentError::Failed("not called by polkit".into())),
    }
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    #[allow(clippy::too_many_arguments)]
    async fn begin_authentication(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        _action_id: String,
        message: String,
        _icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> Result<(), AgentError> {
        check_sender(connection, &header).await?;
        let users = user_names(&identities);
        if users.is_empty() {
            return Err(AgentError::Failed("no user can authenticate".into()));
        }
        let request = Request {
            message,
            command: details.get("command_line").cloned().unwrap_or_default(),
            cookie: cookie.clone(),
            users,
        };
        let (sender, receiver) = oneshot::channel();
        let pid = start_dialog(&request, sender).map_err(|e| AgentError::Failed(e.to_string()))?;
        self.running.lock().unwrap().insert(cookie.clone(), pid);
        let success = receiver.await.unwrap_or(false);
        self.running.lock().unwrap().remove(&cookie);
        if success { Ok(()) } else { Err(AgentError::Cancelled("dismissed".into())) }
    }

    async fn cancel_authentication(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        cookie: String,
    ) -> Result<(), AgentError> {
        check_sender(connection, &header).await?;
        let pid = self.running.lock().unwrap().get(&cookie).copied();
        if let Some(pid) = pid.and_then(|p| Pid::from_raw(p as i32)) {
            let _ = kill_process(pid, Signal::TERM);
        }
        Ok(())
    }
}

/// Starts the dialog and reports from a waiting thread whether it succeeded.
fn start_dialog(request: &Request, done: oneshot::Sender<bool>) -> std::io::Result<u32> {
    let mut child = Command::new("/proc/self/exe")
        .arg("--dialog")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    // The cookie goes through the pipe: other users could read the arguments.
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(request.encode().as_bytes())?;
    }
    let pid = child.id();
    std::thread::Builder::new().stack_size(32 * 1024).spawn(move || {
        let success = child.wait().is_ok_and(|status| status.success());
        let _ = done.send(success);
    })?;
    Ok(pid)
}

/// Names for the identities polkit offers, the current user first.
fn user_names(identities: &[(String, HashMap<String, OwnedValue>)]) -> Vec<String> {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let me = rustix::process::getuid().as_raw();
    let mut uids: Vec<u32> = identities
        .iter()
        .filter(|(kind, _)| kind == "unix-user")
        .filter_map(|(_, details)| u32::try_from(details.get("uid")?).ok())
        .collect();
    uids.sort_by_key(|uid| (*uid != me, *uid));
    uids.dedup();
    uids.iter().filter_map(|uid| user_name(&passwd, *uid)).collect()
}

fn user_name(passwd: &str, uid: u32) -> Option<String> {
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        (fields.nth(1)?.parse() == Ok(uid)).then(|| name.to_string())
    })
}

/// The elogind session we belong to.
fn session_id(connection: &Connection) -> zbus::Result<String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && !id.is_empty()
    {
        return Ok(id);
    }
    let reply = connection.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1/session/auto",
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.freedesktop.login1.Session", "Id"),
    )?;
    let value: OwnedValue = reply.body().deserialize()?;
    Ok(String::try_from(value)?)
}

fn register(connection: &Connection) -> zbus::Result<()> {
    let session = session_id(connection)?;
    let subject = ("unix-session", HashMap::from([("session-id", Value::from(session.as_str()))]));
    let language = locale::current(&Config::load()).posix;
    connection.call_method(
        Some(POLKIT),
        "/org/freedesktop/PolicyKit1/Authority",
        Some("org.freedesktop.PolicyKit1.Authority"),
        "RegisterAuthenticationAgent",
        &(subject, language, PATH),
    )?;
    Ok(())
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let connection = connection::Builder::system()?
        .serve_at(PATH, Agent { running: Mutex::default() })?
        .build()?;
    // Watch first, so a restart of polkitd in between is not missed.
    let bus = DBusProxy::new(&connection)?;
    let changes = bus.receive_name_owner_changed_with_args(&[(0, POLKIT)])?;
    register(&connection)?;
    for change in changes {
        let args = change.args()?;
        if args.new_owner().is_some()
            && let Err(error) = register(&connection)
        {
            // Also reported for the start that our own first call triggered.
            log!("cannot register with polkit: {error}");
        }
    }
    Err("the system bus is gone".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_passwd() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nanna:x:1000:1000::/home/anna:/bin/sh\nbad\n";
        assert_eq!(user_name(passwd, 1000).as_deref(), Some("anna"));
        assert_eq!(user_name(passwd, 5), None);
    }
}
