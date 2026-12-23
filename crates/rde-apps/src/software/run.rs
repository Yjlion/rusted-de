//! Runs `apk`, `flatpak` and our own root tool. All of it blocks, so none of it belongs on
//! the thread of the window.

use rde_common::{desktop, log, xdg};
use rde_packages::Plan;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

const PACKAGES: &str = "/usr/libexec/rde-packages";
pub const FLATHUB: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// The password question was closed or not answered correctly.
    Refused,
    /// The last thing the program said.
    Said(String),
}

/// Flatpak keeps programs of one user and of everybody apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    User,
    System,
}

impl Scope {
    fn option(self) -> &'static str {
        if self == Self::User { "--user" } else { "--system" }
    }
}

fn failed(error: std::io::Error) -> Fail {
    Fail::Said(error.to_string())
}

fn run(command: &mut Command, progress: impl FnMut(f32)) -> Result<(), Fail> {
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::piped()).spawn_with_errors().map_err(failed)?;
    let ours = command.get_program() == "pkexec";
    let output = child.stdout.take().map(|stdout| (OwnedFd::from(stdout).into(), false));
    finish(child, &format!("{command:?}"), ours, output, progress)
}

/// Runs a program that wants a terminal to ask its questions, and says yes to them.
fn run_agreeing(mut command: Command, progress: impl FnMut(f32)) -> Result<(), Fail> {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let open = || {
        let ours = openpt(flags)?;
        grantpt(&ours)?;
        unlockpt(&ours)?;
        let name = ptsname(&ours, Vec::new())?;
        let theirs = fs::File::options()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NOCTTY.bits() as i32)
            .open(std::ffi::OsStr::from_bytes(name.as_bytes()))?;
        Ok((fs::File::from(ours), theirs))
    };
    let (ours, theirs) = open().map_err(failed)?;
    command.stdin(theirs.try_clone().map_err(failed)?).stdout(theirs);
    let child = command.spawn_with_errors().map_err(failed)?;
    let shown = format!("{command:?}");
    // It holds the other end, without which reading would never end.
    drop(command);
    finish(child, &shown, false, Some((ours, true)), progress)
}

trait SpawnWithErrors {
    fn spawn_with_errors(&mut self) -> std::io::Result<Child>;
}

impl SpawnWithErrors for Command {
    fn spawn_with_errors(&mut self) -> std::io::Result<Child> {
        self.env("LC_ALL", "C.UTF-8").envs(desktop::session_bus()).stderr(Stdio::piped()).spawn()
    }
}

fn finish(
    mut child: Child,
    shown: &str,
    pkexec: bool,
    output: Option<(fs::File, bool)>,
    progress: impl FnMut(f32),
) -> Result<(), Fail> {
    let stderr = child.stderr.take();
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(stderr) = stderr {
            let _ = stderr.take(1 << 20).read_to_end(&mut text);
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    if let Some((file, agree)) = output {
        follow(file, agree, progress);
    }
    let status = child.wait().map_err(failed)?;
    let errors = errors.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    log!("{shown}: {status}\n{}", errors.trim());
    let last = errors.lines().rev().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let refused = pkexec && matches!(status.code(), Some(126 | 127))
        // How pkcheck and Flatpak report the same thing.
        || errors.contains("Not authorized")
        || errors.contains("Authentication request was dismissed")
        || errors.contains("not allowed for user");
    Err(if refused { Fail::Refused } else { Fail::Said(last.into()) })
}

/// Reads until the other side closes: progress from whole lines, questions from the rest.
fn follow(mut file: fs::File, agree: bool, mut progress: impl FnMut(f32)) {
    let mut line = Vec::new();
    let mut chunk = [0; 4096];
    // A terminal reports an error at the end instead of nothing.
    while let Ok(length @ 1..) = file.read(&mut chunk) {
        for &byte in &chunk[..length] {
            if byte != b'\n' {
                line.push(byte);
                continue;
            }
            if let Some(part) = fraction(&String::from_utf8_lossy(&line)) {
                progress(part);
            }
            line.clear();
        }
        if agree && let Some(answer) = answer(&line) {
            let _ = file.write_all(answer);
            line.clear();
        }
    }
}

/// `Proceed? [Y/n]: `, or `Which do you want to use (0 to abort)? [0-3]: `.
fn answer(line: &[u8]) -> Option<&'static [u8]> {
    let question = line.strip_suffix(b"]: ")?;
    Some(if question.last().is_some_and(u8::is_ascii_digit) { b"1\n" } else { b"y\n" })
}

/// `97500/686601 install` from apk, or `Installing 2/5… 40%` from Flatpak.
fn fraction(line: &str) -> Option<f32> {
    let word = line.split_whitespace().find(|w| w.contains('/') && !w.starts_with('('))?;
    let (done, total) = word.trim_end_matches('…').split_once('/')?;
    let (done, total): (f32, f32) = (done.parse().ok()?, total.parse().ok()?);
    if total <= 0.0 {
        return None;
    }
    if line.contains("Installing") || line.contains("Updating") {
        let percent = line.split_whitespace().find_map(|w| w.strip_suffix('%')?.parse().ok());
        let percent: f32 = percent.unwrap_or(0.0);
        return Some(((done - 1.0 + percent / 100.0) / total).clamp(0.0, 1.0));
    }
    Some((done / total).clamp(0.0, 1.0))
}

fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command.args(arguments).env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
    let output = command.output().inspect_err(|error| log!("{program}: {error}")).ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

// --- Alpine packages ---

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Package {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "installed-size")]
    pub size: u64,
}

fn query(arguments: &[&str], fields: &str) -> Vec<Package> {
    let mut all = vec!["query", "--format", "json", "--fields", fields];
    all.extend(arguments);
    let text = output("apk", &all).unwrap_or_default();
    // Nothing at all is printed when nothing was found.
    if text.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(&text).unwrap_or_else(|error| {
        log!("apk query: {error}");
        Vec::new()
    })
}

pub fn packages(names: &[&str]) -> Vec<Package> {
    let mut arguments = vec!["--available"];
    arguments.extend(names);
    query(&arguments, "name,version,description,license,url,installed-size")
}

/// Everything in the repositories: names and descriptions only.
pub fn all_packages() -> Vec<Package> {
    query(&["--available", "*"], "name,description")
}

pub fn installed_packages() -> HashMap<String, Package> {
    let all = query(&["--installed", "*"], "name,version,description,installed-size");
    all.into_iter().map(|package| (package.name.clone(), package)).collect()
}

/// Packages somebody asked for, rather than ones that came along.
pub fn world() -> Vec<String> {
    let text = fs::read_to_string("/etc/apk/world").unwrap_or_default();
    let end = |c: char| "=<>~@".contains(c);
    text.split_whitespace()
        .filter(|word| !word.starts_with(['!', '.']))
        .filter_map(|word| word.split(end).next().map(String::from))
        .collect()
}

/// What `apk ARGUMENTS` would do. Needs no root.
pub fn simulate(arguments: &[&str]) -> Result<Plan, Fail> {
    let output = Command::new("apk")
        .args(arguments)
        .arg("--simulate")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| Fail::Said(error.to_string()))?;
    if output.status.success() {
        return Ok(Plan::parse(&String::from_utf8_lossy(&output.stdout)));
    }
    let errors = String::from_utf8_lossy(&output.stderr).trim().to_string();
    log!("apk {arguments:?}: {errors}");
    Err(Fail::Said(errors.lines().take(3).collect::<Vec<_>>().join("\n")))
}

/// Through polkit: `refresh`, `add NAME`, `remove NAME` or `upgrade`.
pub fn change_packages(arguments: &[&str], progress: impl FnMut(f32)) -> Result<(), Fail> {
    // The word decides which question polkit asks.
    let word = if arguments == ["refresh"] { None } else { Some("change") };
    run(Command::new("pkexec").arg(PACKAGES).args(word).args(arguments), progress)
}

// --- Flatpak ---

#[derive(Clone, Debug, PartialEq)]
pub struct Flatpak {
    pub scope: Scope,
    pub id: String,
    pub name: String,
    pub version: String,
    pub size: String,
}

/// Columns are separated by tabs once the output is no terminal.
fn columns(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines().map(|line| line.split('\t').map(str::trim).collect())
}

fn parse_list(text: &str) -> Vec<Flatpak> {
    columns(text)
        .filter_map(|line| {
            let [scope, id, name, version, size] = line.try_into().ok()?;
            let scope = if scope == "user" { Scope::User } else { Scope::System };
            // The heading, which some versions print.
            (id.contains('.')).then(|| Flatpak {
                scope,
                id: id.into(),
                name: name.into(),
                version: version.into(),
                // The space in it is one that does not break.
                size: size.replace('\u{a0}', " "),
            })
        })
        .collect()
}

pub fn flatpaks() -> Vec<Flatpak> {
    let list = "--columns=installation,application,name,version,size";
    parse_list(&output("flatpak", &["list", "--app", list]).unwrap_or_default())
}

/// Asks the network.
pub fn flatpak_updates(scope: Scope) -> Vec<Flatpak> {
    let list = "--columns=application,name,version,download-size";
    let text = output("flatpak", &["remote-ls", "--updates", "--app", scope.option(), list]);
    let name = if scope == Scope::User { "user" } else { "system" };
    let text: String =
        text.unwrap_or_default().lines().map(|line| format!("{name}\t{line}\n")).collect();
    parse_list(&text)
}

pub fn has_flathub(scope: Scope) -> bool {
    let text = output("flatpak", &["remotes", scope.option(), "--columns=name"]);
    text.is_some_and(|text| text.lines().any(|line| line.trim() == "flathub"))
}

pub fn add_flathub(scope: Scope) -> Result<(), Fail> {
    let arguments = ["remote-add", scope.option(), "--if-not-exists", "flathub", FLATHUB];
    run(Command::new("flatpak").args(arguments), |_| {})
}

/// Fetches the catalogue.
pub fn refresh_flathub(scope: Scope) -> Result<(), Fail> {
    run(Command::new("flatpak").args(["update", "--appstream", scope.option(), "flathub"]), |_| {})
}

pub fn change_flatpak(
    command: &str,
    scope: Scope,
    id: Option<&str>,
    progress: impl FnMut(f32),
) -> Result<(), Fail> {
    let remote = (command == "install").then_some("flathub");
    if scope == Scope::User {
        let mut flatpak = Command::new("flatpak");
        return run(flatpak.args([command, "-y", "--user"]).args(remote).args(id), progress);
    }
    // With -y Flatpak would also keep polkit from asking, so it gets a terminal and answers.
    // For a download it would ask once for every part, and only afterwards. The permission
    // that pkcheck gets first, for the process that becomes Flatpak, covers all of them.
    const ASK: &str = r#"test "$0" = org.freedesktop.Flatpak.app-uninstall ||
        pkcheck --action-id "$0" --process $$ -u >/dev/null && exec "$@""#;
    let action = format!("org.freedesktop.Flatpak.app-{command}");
    let mut shell = Command::new("sh");
    shell.args(["-c", ASK, &action, "flatpak", command, "--system"]).args(remote).args(id);
    shell.env("FLATPAK_FANCY_OUTPUT", "0");
    run_agreeing(shell, progress)
}

/// Runtimes that nothing uses any more take a lot of space. With `-y`, so without another
/// question: for all users this works only where polkit asks for no password.
pub fn remove_unused(scope: Scope) {
    let _ =
        run(Command::new("flatpak").args(["uninstall", "-y", "--unused", scope.option()]), |_| {});
}

/// The catalogue Flatpak keeps, and the folder with its icons.
pub fn flathub_catalogue() -> Option<(PathBuf, PathBuf)> {
    let arch = std::env::consts::ARCH;
    [xdg::data_home().join("flatpak"), "/var/lib/flatpak".into()].into_iter().find_map(|base| {
        let dir = base.join(format!("appstream/flathub/{arch}/active"));
        let file = dir.join("appstream.xml.gz");
        file.is_file().then(|| (file, dir.join("icons/64x64")))
    })
}

// --- Catalogue of Alpine ---

/// `v3.25`, or `edge`.
fn release(text: &str) -> Option<String> {
    let text = text.trim();
    if text.contains("_alpha") {
        return Some("edge".into());
    }
    let mut parts = text.split('.');
    let (major, minor): (u32, u32) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    Some(format!("v{major}.{minor}"))
}

/// Files of the catalogue, whether they exist or not, and the folder with the icons.
pub fn alpine_catalogue() -> (PathBuf, PathBuf) {
    let dir = super::index::cache().join("alpine");
    (dir.join("components.xml.gz"), dir.join("icons"))
}

pub fn fetch_alpine_catalogue() -> Result<(), Fail> {
    let failed = |error: std::io::Error| Fail::Said(error.to_string());
    let release = fs::read_to_string("/etc/alpine-release").ok().and_then(|text| release(&text));
    let release = release.ok_or(Fail::Said("this is not Alpine Linux".into()))?;
    let base = format!("https://appstream.alpinelinux.org/data/{release}/community");
    let (file, icons) = alpine_catalogue();
    fs::create_dir_all(&icons).map_err(failed)?;
    let new = file.with_extension("new");
    let fetch = |name: &str| {
        let address = format!("{base}/{name}");
        run(Command::new("wget").args(["-q", "-T", "30", "-O"]).arg(&new).arg(address), |_| {})
    };
    fetch(&format!("Components-{}.xml.gz", std::env::consts::ARCH))?;
    fs::rename(&new, &file).map_err(failed)?;
    // Programs without an icon are better than none.
    if fetch("icons-64x64.tar.gz").is_ok() {
        let _ = run(Command::new("tar").arg("-xzf").arg(&new).arg("-C").arg(&icons), |_| {});
    }
    let _ = fs::remove_file(&new);
    Ok(())
}

// --- This computer ---

/// Whether everything is gone after a restart.
pub fn live_system() -> bool {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut root = mounts.lines().filter_map(|line| {
        let mut words = line.split(' ').skip(1);
        (words.next() == Some("/")).then(|| words.next().unwrap_or_default().to_string())
    });
    matches!(root.next_back().as_deref(), Some("overlay" | "tmpfs"))
}

pub fn free_space() -> u64 {
    rustix::fs::statvfs("/").map_or(0, |fs| fs.f_bavail * fs.f_frsize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_questions() {
        let script = r#"test -t 0 && test -t 1 || exit 1
            printf 'Which one? [0-2]: '; read a; test "$a" = 1 || exit 2
            printf 'Proceed? [Y/n]: '; read b; test "$b" = y || exit 3
            echo 'Installing 1/2… 50%'; echo problem >&2; exit "$0""#;
        let run = |code| {
            let mut parts = Vec::new();
            let mut shell = Command::new("sh");
            shell.args(["-c", script, code]);
            (run_agreeing(shell, |part| parts.push(part)), parts)
        };
        assert_eq!(run("0"), (Ok(()), vec![0.25]));
        assert_eq!(run("4"), (Err(Fail::Said("problem".into())), vec![0.25]));
        assert_eq!(answer(b"Installing [1]"), None);
    }

    #[test]
    fn progress() {
        assert_eq!(fraction("343300/686600 install"), Some(0.5));
        assert_eq!(fraction("(1/4) Installing lsof (4.99.7-r0)"), None);
        assert_eq!(fraction("Installing 2/4… ████ 50%  1.2 MB/s"), Some(0.375));
        assert_eq!(fraction("Installing app/org.x.Y/x86_64/stable"), None);
        assert_eq!(fraction("0/0 install"), None);
        assert_eq!(fraction(""), None);
    }

    #[test]
    fn flatpak_lists() {
        let text = "user\torg.gimp.GIMP\tGIMP\t3.0\t300.5\u{a0}MB\n\
                    system\torg.x.Y\tY\t\t1 MB\nbroken line\n";
        let list = parse_list(text);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].scope, list[0].size.as_str()), (Scope::User, "300.5 MB"));
        assert_eq!((list[1].scope, list[1].version.as_str()), (Scope::System, ""));
    }

    #[test]
    fn releases() {
        assert_eq!(release("3.25.0\n").as_deref(), Some("v3.25"));
        assert_eq!(release("3.26_alpha20261201").as_deref(), Some("edge"));
        assert_eq!(release("Debian"), None);
    }

    #[test]
    fn package_lists() {
        let text = r#"[{"name":"a","version":"1-r0","installed-size":5},{"name":"b"}]"#;
        let all: Vec<Package> = serde_json::from_str(text).unwrap();
        assert_eq!((all[0].size, all[1].version.as_str()), (5, ""));
    }
}
