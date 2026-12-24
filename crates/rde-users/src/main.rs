//! Runs as root: `pkexec` starts it after the user has authenticated; it does one thing
//! and exits.
//!
//! Rules: a fixed set of commands, arguments checked against strict patterns, no shell, no
//! environment. Passwords come through stdin, because everybody can read the arguments of
//! a program. Only people are touched, never root or the accounts of services.

use rde_common::config::write_atomic;
use rde_users::{ADMINS, Refusal, User, list, valid_full_name, valid_name, valid_password};
use std::fmt::Display;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

const USAGE: &str = "\
Usage: rde-users COMMAND        passwords are read from standard input
  own-password                         for the user who called pkexec
  manage add NAME admin|normal FULL-NAME
  manage full-name NAME FULL-NAME
  manage role NAME admin|normal
  manage password NAME
  manage remove NAME keep|delete       what to do with the files";
/// What a person at the computer needs, as `rde-setup` gives it.
const GROUPS: [&str; 4] = ["audio", "video", "netdev", "plugdev"];

#[derive(Debug, PartialEq)]
enum Task {
    Add { name: String, admin: bool, full_name: String },
    FullName(String, String),
    Role(String, bool),
    Password(String),
    OwnPassword,
    Remove { name: String, delete: bool },
}

/// polkit asks different questions depending on the first word.
fn parse(args: &[&str]) -> Option<Task> {
    match args {
        ["own-password"] => Some(Task::OwnPassword),
        ["manage", rest @ ..] => manage(rest),
        _ => None,
    }
}

fn manage(args: &[&str]) -> Option<Task> {
    let admin = |role: &str| match role {
        "admin" => Some(true),
        "normal" => Some(false),
        _ => None,
    };
    if args.get(1).is_some_and(|name| !valid_name(name)) {
        return None;
    }
    Some(match args {
        ["add", name, role, full_name] if valid_full_name(full_name) => Task::Add {
            name: name.to_string(),
            admin: admin(role)?,
            full_name: full_name.to_string(),
        },
        ["full-name", name, full_name] if valid_full_name(full_name) => {
            Task::FullName(name.to_string(), full_name.to_string())
        }
        ["role", name, role] => Task::Role(name.to_string(), admin(role)?),
        ["password", name] => Task::Password(name.to_string()),
        ["remove", name, "keep"] => Task::Remove { name: name.to_string(), delete: false },
        ["remove", name, "delete"] => Task::Remove { name: name.to_string(), delete: true },
        _ => return None,
    })
}

enum Failure {
    Refused(Refusal),
    Broken(String),
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

fn broken(error: impl Display) -> Failure {
    Failure::Broken(error.to_string())
}

type Done = Result<(), Failure>;

/// BusyBox by name: other packages bring programs that are called the same but take other
/// options.
fn command(applet: &str, args: &[&str]) -> Command {
    let mut command = Command::new("/bin/busybox");
    command
        .arg(applet)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .current_dir("/");
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command
}

fn run(applet: &str, args: &[&str]) -> Done {
    let status = command(applet, args).status().map_err(broken)?;
    if status.success() { Ok(()) } else { Err(broken(format!("{applet}: {status}"))) }
}

fn find(name: &str) -> Result<User, Refusal> {
    list().into_iter().find(|user| user.name == name).ok_or(Refusal::Unknown)
}

fn caller() -> Option<u32> {
    std::env::var("PKEXEC_UID").ok()?.parse().ok()
}

fn read_password() -> Result<String, Failure> {
    let mut text = String::new();
    // More than the longest one, but not without end.
    std::io::stdin().take(1024).read_to_string(&mut text).map_err(|_| Refusal::BadPassword)?;
    let password = text.strip_suffix('\n').unwrap_or(&text);
    if valid_password(password) { Ok(password.into()) } else { Err(Refusal::BadPassword.into()) }
}

fn set_password(name: &str, password: &str) -> Done {
    let mut child =
        command("chpasswd", &["-c", "sha512"]).stdin(Stdio::piped()).spawn().map_err(broken)?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(format!("{name}:{password}\n").as_bytes()).map_err(broken)?;
    }
    let status = child.wait().map_err(broken)?;
    if status.success() { Ok(()) } else { Err(broken(format!("chpasswd: {status}"))) }
}

fn set_role(name: &str, admin: bool) -> Done {
    if admin { run("addgroup", &[name, ADMINS]) } else { run("delgroup", &[name, ADMINS]) }
}

/// Whether somebody else may still change the system.
fn other_admin(name: &str) -> bool {
    list().iter().any(|user| user.admin && user.name != name)
}

/// Whether `/etc/passwd` or `/etc/group` has a line for this name.
fn in_file(file: &str, name: &str) -> bool {
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines().any(|line| line.split(':').next() == Some(name))
}

fn add(name: &str, admin: bool, full_name: &str) -> Done {
    let password = read_password()?;
    // Groups too: every user gets one of the same name.
    if in_file("/etc/passwd", name) || in_file("/etc/group", name) {
        return Err(Refusal::Exists.into());
    }
    let home = format!("/home/{name}");
    // The files in it may belong to somebody else.
    if fs::symlink_metadata(&home).is_ok() {
        return Err(Refusal::Home.into());
    }
    run("adduser", &["-D", "-g", full_name, "-h", &home, "-s", "/bin/sh", name])?;
    let rest = || -> Done {
        // `plugdev` only exists where something needs it.
        for group in GROUPS.into_iter().filter(|group| in_file("/etc/group", group)) {
            run("addgroup", &[name, group])?;
        }
        set_password(name, &password)?;
        if admin { set_role(name, true) } else { Ok(()) }
    };
    rest().inspect_err(|_| {
        // Half a user is worse than none.
        let _ = run("deluser", &["--remove-home", name]);
    })
}

/// `/etc/passwd` with another full name for `name`.
fn with_full_name(passwd: &str, name: &str, full_name: &str) -> String {
    let mut out = String::with_capacity(passwd.len() + full_name.len());
    for line in passwd.lines() {
        let mut fields: Vec<&str> = line.split(':').collect();
        if fields.len() == 7 && fields[0] == name {
            fields[4] = full_name;
        }
        out.push_str(&fields.join(":"));
        out.push('\n');
    }
    out
}

/// Programs that run as this user.
fn logged_in(uid: u32) -> bool {
    let Ok(processes) = fs::read_dir("/proc") else { return true };
    processes
        .flatten()
        .filter(|entry| entry.file_name().as_encoded_bytes()[0].is_ascii_digit())
        .any(|entry| entry.metadata().is_ok_and(|meta| meta.uid() == uid))
}

fn remove(name: &str, delete: bool) -> Done {
    let user = find(name)?;
    if caller() == Some(user.uid) {
        return Err(Refusal::Yourself.into());
    }
    if user.admin && !other_admin(name) {
        return Err(Refusal::LastAdmin.into());
    }
    if logged_in(user.uid) {
        return Err(Refusal::LoggedIn.into());
    }
    let home = Path::new("/home").join(name);
    let usual = check_home(&user, &home);
    if delete {
        usual?;
    }
    run("deluser", &[name])?;
    if usual.is_err() || !home.exists() {
        return Ok(());
    }
    if delete {
        // Does not follow links that lead out of it.
        fs::remove_dir_all(&home).map_err(broken)
    } else {
        // The next new user gets the free number, but must not get the files with it.
        std::os::unix::fs::chown(&home, Some(0), Some(0)).map_err(broken)?;
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).map_err(broken)
    }
}

/// Only a real folder in its usual place that belongs to the user, with nothing mounted
/// inside.
fn check_home(user: &User, home: &Path) -> Result<(), Refusal> {
    if Path::new(&user.home) != home {
        return Err(Refusal::Home);
    }
    let meta = match fs::symlink_metadata(home) {
        Ok(meta) => meta,
        // Gone already.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(Refusal::Home),
    };
    let mounts = fs::read_to_string("/proc/mounts").map_err(|_| Refusal::Home)?;
    let mounted = mounts
        .lines()
        .filter_map(|line| line.split(' ').nth(1))
        .any(|place| Path::new(place).starts_with(home));
    if meta.is_dir() && meta.uid() == user.uid && !mounted { Ok(()) } else { Err(Refusal::Home) }
}

fn act(task: Task) -> Done {
    match task {
        Task::Add { name, admin, full_name } => add(&name, admin, &full_name),
        Task::FullName(name, full_name) => {
            find(&name)?;
            let file = Path::new("/etc/passwd");
            let text = fs::read_to_string(file).map_err(broken)?;
            write_atomic(file, with_full_name(&text, &name, &full_name).as_bytes()).map_err(broken)
        }
        Task::Role(name, admin) => {
            let user = find(&name)?;
            if user.admin == admin {
                return Ok(());
            }
            if !admin && !other_admin(&name) {
                return Err(Refusal::LastAdmin.into());
            }
            set_role(&name, admin)
        }
        Task::Password(name) => {
            find(&name)?;
            set_password(&name, &read_password()?)
        }
        Task::OwnPassword => {
            let uid = caller().ok_or(Refusal::Unknown)?;
            let user = list().into_iter().find(|user| user.uid == uid).ok_or(Refusal::Unknown)?;
            set_password(&user.name, &read_password()?)
        }
        Task::Remove { name, delete } => remove(&name, delete),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> =
        std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let Some(task) = parse(&args.iter().map(String::as_str).collect::<Vec<_>>()) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if !rustix::process::geteuid().is_root() {
        eprintln!("rde-users: only root can do this; use pkexec");
        return ExitCode::from(2);
    }
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    match act(task) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Refused(refusal)) => {
            eprintln!("rde-users: {refusal}");
            ExitCode::from(refusal as u8)
        }
        Err(Failure::Broken(error)) => {
            eprintln!("rde-users: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_what_the_settings_send() {
        assert_eq!(
            manage(&["add", "anna", "admin", "Anna Ä"]),
            Some(Task::Add { name: "anna".into(), admin: true, full_name: "Anna Ä".into() })
        );
        assert!(manage(&["add", "anna", "normal", ""]).is_some());
        assert_eq!(manage(&["role", "a", "normal"]), Some(Task::Role("a".into(), false)));
        assert_eq!(parse(&["own-password"]), Some(Task::OwnPassword));
        assert_eq!(
            manage(&["remove", "a", "delete"]),
            Some(Task::Remove { name: "a".into(), delete: true })
        );
    }

    #[test]
    fn rejects_everything_else() {
        for args in [
            &[][..],
            &["add"],
            &["add", "anna"],
            &["add", "anna", "root", "x"],
            &["add", "-D", "admin", "x"],
            &["add", "../x", "admin", "x"],
            &["add", "anna", "admin", "a:0:0"],
            &["add", "anna", "admin", "a\nroot::0:0::/:/bin/sh"],
            &["full-name", "anna", "a,b"],
            &["password"],
            &["password", "anna", "secret"],
            &["own-password", "root"],
            &["remove", "anna"],
            &["remove", "anna", "purge"],
            &["remove", "anna", "delete", "x"],
            &["remove", "", "keep"],
            &["shell", "anna", "/bin/sh"],
        ] {
            assert_eq!(manage(args), None, "{args:?}");
            assert_eq!(parse(args), None, "{args:?}");
        }
        assert_eq!(parse(&["manage", "own-password"]), None);
        assert!(parse(&["manage", "password", "anna"]).is_some());
        assert_eq!(parse(&["password", "anna"]), None);
    }

    #[test]
    fn full_names() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nanna:x:1000:1000:A:/home/anna:/bin/sh\n";
        let new = with_full_name(passwd, "anna", "Anna B");
        assert_eq!(new, passwd.replace(":A:", ":Anna B:"));
        assert_eq!(with_full_name(passwd, "ben", "x"), passwd);
    }

    #[test]
    fn homes() {
        let uid = rustix::process::geteuid().as_raw();
        let dir = std::env::temp_dir().join(format!("rde-users-{}", std::process::id()));
        fs::create_dir_all(dir.join("real")).unwrap();
        std::os::unix::fs::symlink("/etc", dir.join("link")).unwrap();
        let user = |home: &Path, uid| User {
            home: home.to_string_lossy().into_owned(),
            uid,
            ..Default::default()
        };
        let (real, link) = (dir.join("real"), dir.join("link"));
        assert_eq!(check_home(&user(&real, uid), &real), Ok(()));
        assert_eq!(check_home(&user(&real, uid + 1), &real), Err(Refusal::Home));
        assert_eq!(check_home(&user(&link, uid), &link), Err(Refusal::Home));
        assert_eq!(check_home(&user(Path::new("/"), uid), &real), Err(Refusal::Home));
        assert_eq!(
            check_home(&user(Path::new("/proc"), 0), Path::new("/proc")),
            Err(Refusal::Home)
        );
        fs::remove_dir_all(dir).unwrap();
        assert!(logged_in(uid));
        assert!(!logged_in(59_999));
    }
}
