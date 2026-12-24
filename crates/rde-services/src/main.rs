//! Runs as root: `pkexec` starts it after the user has authenticated; it does one thing
//! and exits.
//!
//! Rules: a fixed set of commands, only services that exist, no shell, no environment.
//! What the system or the desktop needs is not stopped, whatever the program that asked
//! says. Logging in from elsewhere never starts with a password that everybody knows.

use rde_common::config::write_atomic;
use rde_services::{KNOWN_PASSWORD, Refusal, SSH, also_stops, exists, find, valid_name};
use rustix::fs::{MemfdFlags, memfd_create};
use std::ffi::{CStr, CString, c_char};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

const USAGE: &str = "\
Usage: rde-rc COMMAND
  change start|stop|restart NAME
  change enable|disable NAME       whether it starts together with the computer
  ssh on|off                       logging in from other computers";
const SERVER: &str = "/usr/sbin/sshd";
const RULES: &str = "/etc/ssh/sshd_config.d/rusted-de.conf";
const RULES_TEXT: &str = "\
# Written by Rusted DE when logging in from other computers was switched on.
# It is not written again while it exists, so changes stay.
PermitRootLogin no
PermitEmptyPasswords no
";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

#[derive(Debug, PartialEq)]
enum Task {
    Change(Action, String),
    Ssh(bool),
}

#[derive(Debug)]
enum Failure {
    Refused(Refusal),
    Broken(String),
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

fn broken(error: impl std::fmt::Display) -> Failure {
    Failure::Broken(error.to_string())
}

/// polkit asks different questions depending on the first word.
fn parse(args: &[&str]) -> Option<Task> {
    match args {
        ["ssh", "on"] => Some(Task::Ssh(true)),
        ["ssh", "off"] => Some(Task::Ssh(false)),
        ["change", action, name] if valid_name(name) => {
            let action = match *action {
                "start" => Action::Start,
                "stop" => Action::Stop,
                "restart" => Action::Restart,
                "enable" => Action::Enable,
                "disable" => Action::Disable,
                _ => return None,
            };
            Some(Task::Change(action, name.to_string()))
        }
        _ => None,
    }
}

/// What a service leaves running must not hold on to the output of this program, or the
/// one that asked would wait for it for ever. So all goes into a file first.
fn openrc(program: &str, arguments: &[&str]) -> Result<(), Failure> {
    let mut said = File::from(memfd_create("rde-rc", MemfdFlags::CLOEXEC).map_err(broken)?);
    let copy = || said.try_clone().map(Stdio::from).map_err(broken);
    let status = Command::new(program)
        .args(arguments)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(copy()?)
        .stderr(copy()?)
        .status()
        .map_err(|error| Failure::Broken(format!("{program}: {error}")))?;
    if status.success() {
        return Ok(());
    }
    let mut text = Vec::new();
    said.seek(SeekFrom::Start(0)).map_err(broken)?;
    said.take(64 * 1024).read_to_end(&mut text).map_err(broken)?;
    Err(Failure::Broken(String::from_utf8_lossy(&text).trim().to_string()))
}

fn change(action: Action, name: &str) -> Result<(), Failure> {
    let service = find(name).ok_or(Refusal::Unknown)?;
    // Turning on what everybody could use would go around the question of `ssh on`.
    if name == SSH && matches!(action, Action::Start | Action::Restart | Action::Enable) {
        check_passwords()?;
    }
    if service.needed && matches!(action, Action::Stop | Action::Restart | Action::Disable) {
        return Err(Refusal::Needed.into());
    }
    if matches!(action, Action::Stop | Action::Restart)
        && also_stops(name).iter().any(|other| other.needed)
    {
        return Err(Refusal::Needed.into());
    }
    match action {
        Action::Start => openrc("/sbin/rc-service", &[name, "start"]),
        Action::Stop => openrc("/sbin/rc-service", &[name, "stop"]),
        Action::Restart => openrc("/sbin/rc-service", &[name, "restart"]),
        Action::Enable if !service.levels.is_empty() => Ok(()),
        Action::Enable => openrc("/sbin/rc-update", &["add", name, "default"]),
        // One by one, because rc-update complains about levels that do not have it.
        Action::Disable => service
            .levels
            .iter()
            .try_for_each(|level| openrc("/sbin/rc-update", &["delete", name, level])),
    }
}

/// Whether somebody in `/etc/shadow` has one of the passwords listed in the other text.
/// The same password looks different there each time it is set.
fn has_known(shadow: &str, known: &str) -> bool {
    let known: Vec<CString> =
        known.lines().filter(|l| !l.is_empty()).filter_map(|l| CString::new(l).ok()).collect();
    shadow
        .lines()
        .filter_map(|line| line.split(':').nth(1))
        // `*` and `!` are not passwords but accounts without one.
        .filter(|hash| hash.starts_with('$'))
        .any(|hash| known.iter().any(|password| is_password(password, hash)))
}

fn is_password(password: &CStr, hash: &str) -> bool {
    unsafe extern "C" {
        // Part of musl. The hash also says how it was made.
        fn crypt(password: *const c_char, hash: *const c_char) -> *const c_char;
    }
    let Ok(hash) = CString::new(hash) else { return false };
    // SAFETY: both are texts with an end; the answer is one, too, or null, and is valid until
    // the next call. There are no other threads.
    unsafe {
        let made = crypt(password.as_ptr(), hash.as_ptr());
        !made.is_null() && CStr::from_ptr(made) == hash.as_c_str()
    }
}

fn check_passwords() -> Result<(), Failure> {
    let known = match fs::read_to_string(KNOWN_PASSWORD) {
        Ok(known) => known,
        // Only the live system has one.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(broken(error)),
    };
    let shadow = fs::read_to_string("/etc/shadow").map_err(broken)?;
    if has_known(&shadow, &known) { Err(Refusal::KnownPassword.into()) } else { Ok(()) }
}

fn ssh(on: bool) -> Result<(), Failure> {
    if !exists(SSH) || !Path::new(SERVER).is_file() {
        return if on { Err(Refusal::NotInstalled.into()) } else { Ok(()) };
    }
    let runs = || find(SSH).is_some_and(|service| service.runs());
    if !on {
        change(Action::Disable, SSH)?;
        return if runs() { change(Action::Stop, SSH) } else { Ok(()) };
    }
    check_passwords()?;
    let rules = Path::new(RULES);
    if !rules.exists() {
        if let Some(folder) = rules.parent() {
            fs::create_dir_all(folder).map_err(broken)?;
        }
        write_atomic(rules, RULES_TEXT.as_bytes()).map_err(broken)?;
    }
    // A restart also makes a server that runs already read the rules.
    change(if runs() { Action::Restart } else { Action::Start }, SSH)?;
    change(Action::Enable, SSH)
}

fn main() -> ExitCode {
    let args: Vec<String> =
        std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let Some(task) = parse(&args.iter().map(String::as_str).collect::<Vec<_>>()) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if !rustix::process::geteuid().is_root() {
        eprintln!("rde-rc: only root can do this; use pkexec");
        return ExitCode::from(2);
    }
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    let done = match task {
        Task::Change(action, name) => change(action, &name),
        Task::Ssh(on) => ssh(on),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Refused(refusal)) => {
            eprintln!("rde-rc: {refusal}");
            ExitCode::from(refusal as u8)
        }
        Err(Failure::Broken(error)) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_what_the_programs_send() {
        for (word, action) in [
            ("start", Action::Start),
            ("stop", Action::Stop),
            ("restart", Action::Restart),
            ("enable", Action::Enable),
            ("disable", Action::Disable),
        ] {
            assert_eq!(parse(&["change", word, "sshd"]), Some(Task::Change(action, "sshd".into())));
        }
        assert_eq!(parse(&["ssh", "on"]), Some(Task::Ssh(true)));
        assert_eq!(parse(&["ssh", "off"]), Some(Task::Ssh(false)));
    }

    #[test]
    fn rejects_everything_else() {
        for args in [
            &[][..],
            &["ssh"],
            &["ssh", "on", "x"],
            &["ssh", "restart"],
            &["start", "sshd"],
            &["change", "start"],
            &["change", "start", ""],
            &["change", "start", "--nodeps"],
            &["change", "start", "../../tmp/x"],
            &["change", "start", "/tmp/x"],
            &["change", "start", "a", "b"],
            &["change", "zap", "sshd"],
            &["change", "status", "sshd"],
            &["", "", ""],
        ] {
            assert_eq!(parse(args), None, "{args:?}");
        }
    }

    #[test]
    fn unknown_services() {
        let result = change(Action::Start, "no-such-service");
        assert!(matches!(result, Err(Failure::Refused(Refusal::Unknown))));
    }

    #[test]
    fn known_passwords() {
        // Both are "live", with different salt. The third is "river77stone".
        let hashes = [
            "$6$saltone1$kWZqdJjeSECi.EuurKXL/4vjwPcynu3BxJZ7WGgyz/pMm6FGpqfO/ALbdHbqyVeUXKy6R2UutdsHSe3Rz2lV90",
            "$6$salttwo2$IyWdhanppz8Uzku6CsleGjKWXrzW4hzlAIqLF0N51EGqSr/cl0wLHtAbce.ZQQZSiY/I7l4lITXi4aO31LBOZ0",
            "$6$saltone1$MVW0Dpyh6za5X1qSf66w5pvPDRA7uP1polV2uvVLG6Kzd/KKeqXOZ/ROTmxtWB2F2FQlZSNmJvtWIeRuhX77D0",
        ];
        let shadow = |hash: &str| format!("root:*::0:::::\nlive:{hash}:19000:0:99999:7:::\n");
        assert!(has_known(&shadow(hashes[0]), "live\n"));
        assert!(has_known(&shadow(hashes[1]), "live\n"));
        assert!(!has_known(&shadow(hashes[2]), "live\n"));
        assert!(!has_known(&shadow(hashes[0]), "\n"));
        assert!(!has_known(&shadow("!"), "live\n") && !has_known(&shadow(""), "live\n"));
    }
}
