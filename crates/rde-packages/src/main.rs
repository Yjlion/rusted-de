//! Runs as root: `pkexec` starts it after the user has authenticated; it does one thing
//! and exits.
//!
//! Rules: a fixed set of commands, plain package names only, no shell, no environment, no
//! way to choose repositories or to skip signature checks. Nothing the system or the
//! desktop needs is removed, whatever the program that asked says.

use rde_common::config::Config;
use rde_common::proxy::Mode;
use rde_packages::{Plan, needed, valid_name};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const USAGE: &str = "\
Usage: rde-packages COMMAND
  refresh              fetch the lists of the repositories
  change add NAME
  change remove NAME
  change upgrade";
const APK: &str = "/sbin/apk";
/// Where apk keeps the lists; the second one exists only if somebody set it up.
const LISTS: [&str; 2] = ["/var/cache/apk", "/etc/apk/cache"];
const HOUR: Duration = Duration::from_secs(3600);

#[derive(Debug, PartialEq)]
enum Task {
    Refresh,
    Add(String),
    Remove(String),
    Upgrade,
}

fn parse(args: &[String]) -> Option<Task> {
    match args {
        [command] if command == "refresh" => Some(Task::Refresh),
        // polkit asks for a password depending on the first word.
        [change, command] if change == "change" && command == "upgrade" => Some(Task::Upgrade),
        [change, command, name] if change == "change" && valid_name(name) => match command.as_str()
        {
            "add" => Some(Task::Add(name.clone())),
            "remove" => Some(Task::Remove(name.clone())),
            _ => None,
        },
        _ => None,
    }
}

impl Task {
    fn arguments(&self) -> Vec<&str> {
        match self {
            Self::Refresh => vec!["update"],
            Self::Add(name) => vec!["add", name],
            Self::Remove(name) => vec!["del", name],
            Self::Upgrade => vec!["upgrade"],
        }
    }
}

fn proxy(config: &Config) -> Vec<(String, String)> {
    if config.proxy.mode != Mode::Manual {
        return Vec::new();
    }
    config.proxy.variables().into_iter().filter(|(_, value)| !value.is_empty()).collect()
}

fn apk(task: &Task) -> Command {
    let mut command = Command::new(APK);
    command
        .args(["--no-interactive", "--wait", "60"])
        .args(task.arguments())
        .env_clear()
        // For the scripts of the packages.
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        // Of the whole computer, checked once more when read; never from the caller.
        .envs(proxy(&Config::load_from(Path::new(Config::SYSTEM))))
        .current_dir("/")
        .stdin(Stdio::null());
    command
}

/// Refuses what would take the system or the desktop apart.
fn check(task: &Task) -> Result<(), String> {
    if let Task::Remove(name) = task
        && needed(name)
    {
        return Err(format!("the system needs {name}"));
    }
    let output = apk(task).arg("--simulate").output().map_err(|e| format!("{APK}: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    match Plan::parse(&String::from_utf8_lossy(&output.stdout)).harms() {
        Some(name) => Err(format!("this would remove {name}, which the system needs")),
        None => Ok(()),
    }
}

/// Whether a folder has lists from the last hour. A changed clock makes them old.
fn fresh(folder: &Path) -> bool {
    std::fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        entry.file_name().to_string_lossy().starts_with("APKINDEX.")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|time| time.elapsed().is_ok_and(|age| age < HOUR))
    })
}

fn run(task: &Task) -> Result<(), String> {
    // A new system has no lists at all, and old ones name files the servers no longer have.
    // Without a network the attempt fails, but a package may still come from a disc.
    if matches!(task, Task::Add(_) | Task::Upgrade) && !LISTS.iter().any(|l| fresh(Path::new(l))) {
        let _ = apk(&Task::Refresh).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    if *task != Task::Refresh {
        check(task)?;
    }
    // The program that asked reads "done/total" lines from the output.
    let mut command = apk(task);
    if *task != Task::Refresh {
        command.args(["--progress-fd", "1"]);
    }
    let status = command.status().map_err(|e| format!("{APK}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("apk: {status}")) }
}

fn main() -> ExitCode {
    let args: Vec<String> =
        std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let Some(task) = parse(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if !rustix::process::geteuid().is_root() {
        eprintln!("rde-packages: only root can do this; use pkexec");
        return ExitCode::from(2);
    }
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    match run(&task) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rde-packages: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(args: &[&str]) -> Option<Task> {
        parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn accepts_what_the_program_sends() {
        assert_eq!(check(&["refresh"]), Some(Task::Refresh));
        assert_eq!(check(&["change", "upgrade"]), Some(Task::Upgrade));
        assert_eq!(check(&["change", "add", "htop"]), Some(Task::Add("htop".into())));
        assert_eq!(check(&["change", "remove", "gtk+3.0"]), Some(Task::Remove("gtk+3.0".into())));
    }

    #[test]
    fn rejects_everything_else() {
        for args in [
            &[][..],
            &["change", "add"],
            &["change", "remove"],
            &["change", "add", ""],
            &["change", "add", "--allow-untrusted"],
            &["change", "add", "a", "b"],
            &["change", "add", "/tmp/a.apk"],
            &["change", "add", "a.apk"],
            &["change", "add", "a@edge"],
            &["change", "upgrade", "--available"],
            &["refresh", "-X"],
            &["change", "refresh"],
            &["upgrade"],
            &["add", "htop"],
            &["change", "fix", "htop"],
            &["change", "", ""],
        ] {
            assert_eq!(check(args), None, "{args:?}");
        }
    }

    #[test]
    fn proxy_of_the_computer() {
        let variables = |text: &str| proxy(&Config::parse(text));
        assert!(variables("").is_empty());
        assert!(variables("[proxy]\nmode = \"inherit\"\nhttp = \"http://a:1\"").is_empty());
        let found = variables("[proxy]\nmode = \"manual\"\nhttp = \"a:1\"");
        assert_eq!(found[0], ("http_proxy".into(), "http://a:1".into()));
        assert_eq!(found.len(), 2);
        assert!(variables("[proxy]\nmode = \"manual\"\nhttp = \"a:1\\nX=1\"").is_empty());
    }

    #[test]
    fn knows_old_lists() {
        let folder = std::env::temp_dir().join(format!("rde-packages-{}", std::process::id()));
        assert!(!fresh(&folder));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("musl.apk"), "").unwrap();
        assert!(!fresh(&folder));
        let list = std::fs::File::create(folder.join("APKINDEX.1a2b.tar.gz")).unwrap();
        assert!(fresh(&folder));
        list.set_modified(std::time::SystemTime::now() - HOUR * 2).unwrap();
        assert!(!fresh(&folder));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn keeps_what_is_needed() {
        for name in ["musl", "rusted-de", "rde-panel", "linux-lts", "apk-tools"] {
            assert!(super::check(&Task::Remove(name.into())).is_err(), "{name}");
        }
    }
}
