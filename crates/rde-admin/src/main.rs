//! The only part of the desktop that runs as root. `pkexec` starts it after the
//! user has authenticated; it does one thing and exits.
//!
//! Rules: a fixed set of commands, arguments checked against strict patterns and
//! the files they name, no shell, no environment, no path taken from the caller.

use rde_common::config::{Config, write_atomic};
use rde_common::locale;
use rde_common::proxy::{self, Mode, Proxy};
use rustix::time::{ClockId, Timespec, clock_settime};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const ZONES: &str = "/usr/share/zoneinfo";
const LAYOUTS: &str = "/usr/share/X11/xkb/symbols";
const USAGE: &str = "\
Usage: rde-admin COMMAND
  timezone ZONE          such as Europe/Berlin
  clock SECONDS          since 1970, UTC
  hostname NAME
  login-language CODE    language of the login screen and of new users
  login-keyboard LAYOUT[,LAYOUT]...
  proxy none|HTTP,HTTPS  addresses for software updates, without a password";

#[derive(Debug, PartialEq)]
enum Task {
    Timezone(String),
    Clock(i64),
    Hostname(String),
    Language(&'static str),
    Keyboard(Vec<String>),
    /// For HTTP and HTTPS.
    Proxy(Option<(String, String)>),
}

fn parse(args: &[String]) -> Option<Task> {
    let [command, value] = args else { return None };
    match command.as_str() {
        "timezone" => valid_zone(value).then(|| Task::Timezone(value.clone())),
        "clock" => {
            // 2020 to 2100: anything else is a mistake that would break logins and TLS.
            let seconds = value.parse().ok()?;
            (1_577_836_800..4_102_444_800).contains(&seconds).then_some(Task::Clock(seconds))
        }
        "hostname" => valid_hostname(value).then(|| Task::Hostname(value.clone())),
        "login-language" => {
            let known = locale::LANGUAGES.iter().find(|l| l.code == value);
            known.map(|language| Task::Language(language.code))
        }
        "login-keyboard" => {
            let layouts: Vec<String> = value.split(',').map(String::from).collect();
            let valid = layouts.len() <= 8 && layouts.iter().all(|l| valid_layout(l));
            valid.then_some(Task::Keyboard(layouts))
        }
        "proxy" if value == "none" => Some(Task::Proxy(None)),
        "proxy" => {
            let (http, https) = value.split_once(',')?;
            // Everybody can read the file.
            let checked = |text: &str| proxy::address(text).filter(|a| !proxy::has_login(a));
            let (http, https) = (checked(http)?, checked(https)?);
            (!http.is_empty() || !https.is_empty()).then_some(Task::Proxy(Some((http, https))))
        }
        _ => None,
    }
}

/// Components such as `America/Argentina/Buenos_Aires`; never `.`, `..` or absolute.
fn valid_zone(zone: &str) -> bool {
    zone.len() <= 64
        && zone.split('/').all(|part| {
            part.starts_with(|c: char| c.is_ascii_uppercase())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c))
        })
}

/// One DNS label.
fn valid_hostname(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// `us` or `us(intl)`.
fn valid_layout(layout: &str) -> bool {
    let word = |text: &str| {
        (1..=32).contains(&text.len())
            && text.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
    };
    match layout.split_once('(') {
        Some((name, rest)) => word(name) && rest.strip_suffix(')').is_some_and(word),
        None => word(layout),
    }
}

fn zone_file(zone: &str) -> io::Result<PathBuf> {
    let path = Path::new(ZONES).join(zone);
    let mut magic = [0; 4];
    fs::File::open(&path)?.read_exact(&mut magic)?;
    if &magic == b"TZif" { Ok(path) } else { Err(io::ErrorKind::InvalidData.into()) }
}

fn run(task: Task) -> io::Result<()> {
    match task {
        Task::Timezone(zone) => {
            let target = zone_file(&zone)?;
            let new = Path::new("/etc/localtime.rde-new");
            match fs::remove_file(new) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => symlink(target, new)?,
            }
            fs::rename(new, "/etc/localtime")?;
            write_atomic(Path::new("/etc/timezone"), format!("{zone}\n").as_bytes())
        }
        Task::Clock(seconds) => {
            clock_settime(ClockId::Realtime, Timespec { tv_sec: seconds, tv_nsec: 0 })?;
            // Keeps the time over a restart. Virtual machines may have no such clock.
            let status = Command::new("/sbin/hwclock").args(["-w", "-u"]).env_clear().status();
            if !status.is_ok_and(|s| s.success()) {
                eprintln!("rde-admin: the hardware clock was not set");
            }
            Ok(())
        }
        Task::Hostname(name) => {
            write_atomic(Path::new("/etc/hostname"), format!("{name}\n").as_bytes())?;
            Ok(rustix::system::sethostname(name.as_bytes())?)
        }
        Task::Language(code) => change_system_config(|config| config.language = code.into()),
        Task::Keyboard(layouts) => {
            for layout in &layouts {
                let name = layout.split('(').next().unwrap_or_default();
                if !Path::new(LAYOUTS).join(name).is_file() {
                    return Err(io::Error::other(format!("no keyboard layout {name}")));
                }
            }
            change_system_config(|config| config.input.layouts = layouts)
        }
        Task::Proxy(None) => change_system_config(|config| config.proxy = Proxy::default()),
        Task::Proxy(Some((http, https))) => change_system_config(|config| {
            config.proxy = Proxy { mode: Mode::Manual, http, https, ..Proxy::default() };
        }),
    }
}

fn change_system_config(change: impl FnOnce(&mut Config)) -> io::Result<()> {
    let file = Path::new(Config::SYSTEM);
    Config::update_file(file, file, change).map(drop)
}

fn main() -> ExitCode {
    let args: Vec<String> =
        std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let Some(task) = parse(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if !rustix::process::geteuid().is_root() {
        eprintln!("rde-admin: only root can do this; use pkexec");
        return ExitCode::from(2);
    }
    // Whatever the caller had set, the files written here are readable by all.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    match run(task) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rde-admin: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(command: &str, value: &str) -> Option<Task> {
        parse(&[command.into(), value.into()])
    }

    #[test]
    fn accepts_what_the_settings_send() {
        for zone in ["Europe/Berlin", "America/Argentina/Buenos_Aires", "Etc/GMT+5", "UTC"] {
            assert_eq!(check("timezone", zone), Some(Task::Timezone(zone.into())));
        }
        assert_eq!(check("clock", "1800000000"), Some(Task::Clock(1_800_000_000)));
        assert!(check("hostname", "old-laptop2").is_some());
        assert_eq!(check("login-language", "pt_BR"), Some(Task::Language("pt_BR")));
        assert!(check("login-keyboard", "us(intl),il").is_some());
        assert_eq!(check("proxy", "none"), Some(Task::Proxy(None)));
        assert_eq!(
            check("proxy", "p.example:3128,"),
            Some(Task::Proxy(Some(("http://p.example:3128".into(), String::new()))))
        );
    }

    #[test]
    fn rejects_everything_else() {
        for zone in ["", "/etc/shadow", "../../etc/shadow", "Europe/../x", "Europe//Berlin", "A\nB"]
        {
            assert_eq!(check("timezone", zone), None, "{zone:?}");
        }
        for time in ["0", "-1", "99999999999", "1e9", ""] {
            assert_eq!(check("clock", time), None, "{time:?}");
        }
        for name in ["", "-a", "a-", "a.b", "a b", "a\n", "ä", &"a".repeat(64)] {
            assert_eq!(check("hostname", name), None, "{name:?}");
        }
        for code in ["", "xx", "en_US", "../de"] {
            assert_eq!(check("login-language", code), None, "{code:?}");
        }
        for layout in ["", "us,", "../us", "us(", "us()", "us(a)b", "us;id", "us\nX=1"] {
            assert_eq!(check("login-keyboard", layout), None, "{layout:?}");
        }
        for proxy in ["", ",", "a:1", "http://me:secret@a:1,", "a:1,b", "a:1\nX=1,", "a:1,b:1,c:1"]
        {
            assert_eq!(check("proxy", proxy), None, "{proxy:?}");
        }
        assert_eq!(parse(&["hostname".into()]), None);
        assert_eq!(parse(&["hostname".into(), "a".into(), "b".into()]), None);
        assert_eq!(check("reboot", "now"), None);
    }
}
