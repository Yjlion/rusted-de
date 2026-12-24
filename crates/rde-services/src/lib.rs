//! The services of OpenRC, as its files tell: nothing here needs root, and nothing starts
//! a program. Also what `rde-rc` and the programs that call it both need to know.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

pub const TOOL: &str = "/usr/libexec/rde-rc";
pub const SCRIPTS: &str = "/etc/init.d";
const LEVELS: &str = "/etc/runlevels";
const STATE: &str = "/run/openrc";
/// Written by the build of the live CD: `/etc/shadow` has this for a password that
/// everybody knows.
pub const KNOWN_PASSWORD: &str = "/etc/rusted-de/known-password";
pub const SSH: &str = "sshd";

/// Without these there is no desktop, no login or no orderly shutdown. What the desktop
/// starts itself, such as sound, is no service.
const NEEDED: [&str; 27] = [
    "bootmisc",
    "cgroups",
    "dbus",
    "devfs",
    "dmesg",
    "elogind",
    "fsck",
    "greetd",
    "hostname",
    "hwdrivers",
    "killprocs",
    "localmount",
    "loopback",
    "machine-id",
    "mdev",
    "modloop",
    "modules",
    "mount-ro",
    "mtab",
    "polkit",
    "procfs",
    "root",
    "sysfs",
    "sysctl",
    "udev",
    "udev-postmount",
    "udev-trigger",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Stopped,
    Started,
    /// Starting, stopping or waiting for something.
    Changing,
    Failed,
    /// It was started, but its process is gone.
    Crashed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub name: String,
    pub description: String,
    pub state: State,
    /// The runlevels that start it.
    pub levels: Vec<String>,
    pub needed: bool,
}

impl Service {
    pub fn runs(&self) -> bool {
        matches!(self.state, State::Started | State::Changing | State::Crashed)
    }
}

/// Why `rde-rc` did not do something; also its exit code.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
pub enum Refusal {
    /// There is no such service.
    Unknown = 10,
    /// The system or the desktop needs it.
    Needed = 11,
    /// The SSH server is not installed.
    NotInstalled = 12,
    /// Everybody knows the password of somebody who could log in.
    KnownPassword = 13,
}

impl Refusal {
    pub fn from_code(code: i32) -> Option<Self> {
        [Self::Unknown, Self::Needed, Self::NotInstalled, Self::KnownPassword]
            .into_iter()
            .find(|refusal| *refusal as i32 == code)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unknown => "there is no such service",
            Self::Needed => "the system needs this service",
            Self::NotInstalled => "openssh-server is not installed",
            Self::KnownPassword => "first change the password, which everybody knows",
        })
    }
}

/// How a call of `rde-rc` ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// The person did not give a password, or may not do this.
    Cancelled,
    Refused(Refusal),
    /// With the last thing OpenRC said.
    Failed(String),
}

/// Runs `rde-rc` as root. Blocks while polkit asks and while the service starts or stops.
pub fn call(arguments: &[&str]) -> Outcome {
    let output = Command::new("pkexec").arg(TOOL).args(arguments).stdin(Stdio::null()).output();
    let output = match output {
        Ok(output) => output,
        Err(error) => return Outcome::Failed(format!("pkexec: {error}")),
    };
    match output.status.code() {
        Some(0) => Outcome::Done,
        // The two codes pkexec itself uses.
        Some(126 | 127) => Outcome::Cancelled,
        code => match code.and_then(Refusal::from_code) {
            Some(refusal) => Outcome::Refused(refusal),
            None => Outcome::Failed(reason(&String::from_utf8_lossy(&output.stderr))),
        },
    }
}

/// The line that tells most: OpenRC marks errors, daemons do not.
fn reason(said: &str) -> String {
    let lines =
        || said.lines().map(|l| l.trim().trim_start_matches("* ")).filter(|l| !l.is_empty());
    let marked = lines().rfind(|l| l.starts_with("ERROR:"));
    let useful = lines().rfind(|l| {
        !l.starts_with("ERROR:") && !l.starts_with('[') && !l.ends_with(']') && !l.ends_with("...")
    });
    useful.or(marked).unwrap_or_default().chars().take(300).collect()
}

/// A plain file name, never an option or a path.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// The script of a service; other files in that folder, such as `functions.sh`, are none.
fn script(folder: &Path, name: &str) -> Option<String> {
    if !valid_name(name) {
        return None;
    }
    let text = fs::read(folder.join(name)).ok()?;
    let text = String::from_utf8_lossy(&text).into_owned();
    let first = text.lines().next()?;
    (first.starts_with("#!") && (first.contains("openrc-run") || first.contains("runscript")))
        .then_some(text)
}

pub fn exists(name: &str) -> bool {
    script(Path::new(SCRIPTS), name).is_some()
}

/// The text of `description="…"`. Shell variables in it would need a shell.
fn description(script: &str) -> String {
    let value = script.lines().find_map(|line| line.strip_prefix("description=")).unwrap_or("");
    let value = value.trim().trim_matches(['"', '\'']);
    if value.contains(['$', '`']) { String::new() } else { value.to_string() }
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().into_string().ok()).collect()
}

fn levels(folder: &Path) -> Vec<(String, Vec<String>)> {
    let mut levels: Vec<_> = names(folder)
        .into_iter()
        .map(|level| (level.clone(), names(&folder.join(level))))
        .collect();
    levels.sort();
    levels
}

/// Whether one of the processes that belong to a service is gone.
fn crashed(state: &Path, name: &str) -> bool {
    let folder = state.join("daemons").join(name);
    names(&folder).iter().any(|file| {
        let text = fs::read_to_string(folder.join(file)).unwrap_or_default();
        let Some(file) = text.lines().find_map(|line| line.strip_prefix("pidfile=")) else {
            return false;
        };
        match fs::read_to_string(file) {
            Ok(pid) => {
                let pid = pid.trim();
                !pid.is_empty()
                    && pid.bytes().all(|b| b.is_ascii_digit())
                    && !Path::new("/proc").join(pid).exists()
            }
            // Not everybody may read all of them.
            Err(error) => error.kind() == std::io::ErrorKind::NotFound && !file.is_empty(),
        }
    })
}

fn state(folder: &Path, name: &str) -> State {
    let is = |what: &str| folder.join(what).join(name).symlink_metadata().is_ok();
    if is("starting") || is("stopping") || is("inactive") {
        State::Changing
    } else if is("started") {
        if crashed(folder, name) { State::Crashed } else { State::Started }
    } else if is("failed") {
        State::Failed
    } else {
        State::Stopped
    }
}

pub fn find(name: &str) -> Option<Service> {
    let script = script(Path::new(SCRIPTS), name)?;
    Some(describe(name, &script, &levels(Path::new(LEVELS))))
}

fn describe(name: &str, script: &str, levels: &[(String, Vec<String>)]) -> Service {
    let levels: Vec<String> = levels
        .iter()
        .filter(|(_, names)| names.iter().any(|n| n == name))
        .map(|(level, _)| level.clone())
        .collect();
    Service {
        name: name.into(),
        description: description(script),
        state: state(Path::new(STATE), name),
        needed: is_needed(name, &levels),
        levels,
    }
}

/// Everything there is, by name.
pub fn all() -> Vec<Service> {
    let folder = Path::new(SCRIPTS);
    let levels = levels(Path::new(LEVELS));
    let mut all: Vec<Service> = names(folder)
        .iter()
        .filter_map(|name| Some(describe(name, &script(folder, name)?, &levels)))
        .collect();
    all.sort_by_key(|service| service.name.to_lowercase());
    all
}

fn is_needed(name: &str, levels: &[String]) -> bool {
    NEEDED.contains(&name) || levels.iter().any(|level| level == "sysinit" || level == "shutdown")
}

/// What stops together with a service, from the text of OpenRC's `deptree`.
fn dependents(tree: &str, name: &str) -> BTreeSet<String> {
    // depinfo_7_needsme_0='crond' belongs to depinfo_7_service='logger'.
    let mut found = BTreeSet::new();
    let entries: Vec<(&str, &str, &str)> = tree
        .lines()
        .filter_map(|line| {
            let (key, value) = line.strip_prefix("depinfo_")?.split_once('=')?;
            let (number, kind) = key.split_once('_')?;
            Some((number, kind, value.trim_matches('\'')))
        })
        .collect();
    let mut open = vec![name.to_string()];
    while let Some(name) = open.pop() {
        let number = entries.iter().find(|(_, kind, value)| *kind == "service" && *value == name);
        let Some((number, ..)) = number else { continue };
        for (_, kind, value) in entries.iter().filter(|(n, ..)| n == number) {
            // The name something goes by, such as `net`, stops with it, too.
            let needs = kind.starts_with("needsme_") || kind.starts_with("iprovide_");
            if needs && *value != name && found.insert(value.to_string()) {
                open.push(value.to_string());
            }
        }
    }
    found
}

/// The running services that stop together with this one.
pub fn also_stops(name: &str) -> Vec<Service> {
    let tree = fs::read_to_string(Path::new(STATE).join("deptree")).unwrap_or_default();
    let found = dependents(&tree, name);
    found.iter().filter_map(|name| find(name)).filter(Service::runs).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names() {
        for name in ["sshd", "net.eth0", "udev-trigger", "rde-splash.vt", "s6"] {
            assert!(valid_name(name), "{name}");
        }
        for name in ["", "-a", "--nodeps", ".", "..", "../sshd", "a/b", "a b", "a\nb", "ä", "a;b"]
        {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn only_scripts() {
        let folder = std::env::temp_dir().join(format!("rde-services-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let text = "#!/sbin/openrc-run\n\ndescription=\"A thing\"\n";
        fs::write(folder.join("thing"), text).unwrap();
        fs::write(folder.join("functions.sh"), "# Allow any sh script\n").unwrap();
        fs::write(folder.join("other"), "#!/bin/sh\n").unwrap();
        assert_eq!(script(&folder, "thing").as_deref(), Some(text));
        assert!(script(&folder, "functions.sh").is_none() && script(&folder, "other").is_none());
        assert!(script(&folder, "../thing").is_none() && script(&folder, "none").is_none());
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(description(text), "A thing");
        assert_eq!(description("description=\"Runs ${x}\""), "");
        assert_eq!(description("name=x\ndescription='It''s'"), "It''s");
        assert_eq!(description("#!/x"), "");
    }

    #[test]
    fn states() {
        let folder = std::env::temp_dir().join(format!("rde-states-{}", std::process::id()));
        for name in ["started", "failed", "starting", "daemons/gone", "daemons/here"] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        for file in ["started/gone", "started/here", "started/plain", "failed/bad", "starting/new"]
        {
            fs::write(folder.join(file), "").unwrap();
        }
        let pid = folder.join("here.pid");
        fs::write(&pid, format!("{}\n", std::process::id())).unwrap();
        fs::write(folder.join("daemons/here/001"), format!("exec=/x\npidfile={}\n", pid.display()))
            .unwrap();
        fs::write(folder.join("daemons/gone/001"), "exec=/x\npidfile=/nowhere.pid\n").unwrap();
        for (name, expected) in [
            ("gone", State::Crashed),
            ("here", State::Started),
            ("plain", State::Started),
            ("bad", State::Failed),
            ("new", State::Changing),
            ("off", State::Stopped),
        ] {
            assert_eq!(state(&folder, name), expected, "{name}");
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn keeps_what_is_needed() {
        assert!(is_needed("dbus", &[]) && is_needed("greetd", &["default".into()]));
        assert!(is_needed("anything", &["sysinit".into()]));
        assert!(!is_needed("sshd", &["default".into()]) && !is_needed("syslog", &["boot".into()]));
    }

    #[test]
    fn finds_dependents() {
        let tree = "depinfo_0_service='networking'\ndepinfo_0_iprovide_0='net'\n\
                    depinfo_1_service='net'\ndepinfo_1_providedby_0='networking'\n\
                    depinfo_1_needsme_0='ntpd'\ndepinfo_1_needsme_1='netmount'\n\
                    depinfo_2_service='ntpd'\ndepinfo_2_ineed_0='net'\ndepinfo_2_needsme_0='a'\n\
                    depinfo_3_service='a'\ndepinfo_3_needsme_0='ntpd'\n\
                    depinfo_4_service='b'\ndepinfo_4_iafter_0='net'\n";
        let found: Vec<_> = dependents(tree, "networking").into_iter().collect();
        assert_eq!(found, ["a", "net", "netmount", "ntpd"]);
        assert!(dependents(tree, "b").is_empty() && dependents(tree, "nothing").is_empty());
    }

    #[test]
    fn picks_the_reason() {
        assert_eq!(
            reason(
                " * Starting x ...\nbind: address in use\n [ !! ]\n * ERROR: x failed to start\n"
            ),
            "bind: address in use"
        );
        assert_eq!(reason(" * ERROR: x failed to start\n"), "ERROR: x failed to start");
        assert_eq!(reason(""), "");
    }
}
