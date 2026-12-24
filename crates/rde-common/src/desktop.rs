//! Desktop entries: finding, parsing and starting applications.

use crate::{config::Config, look};
use crate::{locale::Language, xdg};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::{env, fs, io};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct App {
    /// File name without `.desktop`.
    pub id: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: String,
    pub terminal: bool,
    pub categories: Vec<String>,
    pub mime_types: Vec<String>,
    /// Lower-case text the menu search looks at.
    pub search: String,
    pub hidden: bool,
}

/// Parses the `[Desktop Entry]` group; `None` if it is not an application.
pub fn parse(id: &str, text: &str, language: &Language) -> Option<App> {
    let short = language.code.split('_').next().unwrap_or(language.code);
    let mut values: BTreeMap<&str, (u8, &str)> = BTreeMap::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
            continue;
        }
        if !inside || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim_end(), value.trim_start());
        let (key, rank) = match key.split_once('[') {
            None => (key, 1),
            Some((key, tag)) => match tag.trim_end_matches(']') {
                tag if tag == language.code => (key, 3),
                tag if tag == short => (key, 2),
                _ => continue,
            },
        };
        let entry = values.entry(key).or_insert((0, ""));
        if rank > entry.0 {
            *entry = (rank, value);
        }
    }
    let get = |key: &str| values.get(key).map(|v| unescape(v.1)).unwrap_or_default();
    let list = |key: &str| {
        get(key).split(';').filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>()
    };
    if get("Type") != "Application" || get("Hidden") == "true" {
        return None;
    }
    let exec = get("Exec");
    let name = get("Name");
    if exec.is_empty() || name.is_empty() {
        return None;
    }
    let only = list("OnlyShowIn");
    let not = list("NotShowIn");
    let is_us = |s: &String| s == "RDE" || s == "wlroots";
    let search = [&name, &get("GenericName"), &get("Keywords"), &get("Comment"), &id.to_string()]
        .map(|s| s.to_lowercase())
        .join("\n");
    Some(App {
        id: id.into(),
        name,
        comment: get("Comment"),
        icon: get("Icon"),
        terminal: get("Terminal") == "true",
        categories: list("Categories"),
        mime_types: list("MimeType"),
        search,
        hidden: get("NoDisplay") == "true"
            || (!only.is_empty() && !only.iter().any(is_us))
            || not.iter().any(is_us)
            || !(get("TryExec").is_empty() || in_path(&get("TryExec"))),
        exec,
    })
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// All applications, sorted by name. Earlier data directories override later ones.
pub fn all(language: &Language) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in xdg::data_dirs() {
        scan(&dir.join("applications"), "", language, &mut seen, &mut apps);
    }
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    apps
}

fn scan(
    dir: &Path,
    prefix: &str,
    language: &Language,
    seen: &mut HashSet<String>,
    apps: &mut Vec<App>,
) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let path = entry.path();
        if let Some(stem) = name.strip_suffix(".desktop") {
            let id = format!("{prefix}{stem}");
            if seen.insert(id.clone())
                && let Ok(text) = fs::read_to_string(&path)
            {
                apps.extend(parse(&id, &text, language));
            }
        } else if entry.file_type().is_ok_and(|t| t.is_dir()) {
            scan(&path, &format!("{prefix}{name}-"), language, seen, apps);
        }
    }
}

pub fn in_path(program: &str) -> bool {
    use rustix::fs::{Access, access};
    if program.contains('/') {
        return access(program, Access::EXEC_OK).is_ok();
    }
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .any(|dir| access(dir.join(program), Access::EXEC_OK).is_ok())
}

/// Splits `Exec` into arguments and fills in its field codes.
pub fn command_line(app: &App, files: &[PathBuf]) -> Vec<String> {
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut word = String::new();
    let (mut started, mut quoted, mut was_quoted) = (false, false, false);
    let mut chars = app.exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                (started, was_quoted) = (true, true);
            }
            '\\' if quoted => word.extend(chars.next()),
            c if c.is_ascii_whitespace() && !quoted => {
                if started {
                    words.push((std::mem::take(&mut word), was_quoted));
                }
                (started, was_quoted) = (false, false);
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push((word, was_quoted));
    }

    let paths = || files.iter().map(|f| f.to_string_lossy().into_owned());
    let mut out = Vec::new();
    for (word, was_quoted) in words {
        match word.as_str() {
            "%f" | "%u" if !was_quoted => out.extend(paths().next()),
            "%F" | "%U" if !was_quoted => out.extend(paths()),
            "%i" if !was_quoted => {
                if !app.icon.is_empty() {
                    out.extend(["--icon".to_string(), app.icon.clone()]);
                }
            }
            _ => {
                let mut expanded = String::new();
                let mut chars = word.chars();
                while let Some(c) = chars.next() {
                    if c != '%' {
                        expanded.push(c);
                        continue;
                    }
                    match chars.next() {
                        Some('%') => expanded.push('%'),
                        Some('c') => expanded.push_str(&app.name),
                        Some('f' | 'u') => expanded.extend(paths().next()),
                        _ => {}
                    }
                }
                out.push(expanded);
            }
        }
    }
    out
}

pub fn launch(app: &App, files: &[PathBuf]) -> io::Result<()> {
    let mut args = command_line(app, files);
    if app.terminal {
        args.splice(0..0, ["rde-terminal".to_string(), "-e".to_string()]);
    }
    spawn(&args)
}

const BUS: &str = "DBUS_SESSION_BUS_ADDRESS";
static HIDDEN_BUS: OnceLock<OsString> = OnceLock::new();

/// Slint asks the desktop portal for colours, which starts three services that stay in
/// memory. Our colours come from our own settings, so its programs do without the session
/// bus. To be called first in `main`; what they start gets the bus back.
pub fn hide_session_bus() {
    if let Some(address) = std::env::var_os(BUS) {
        let _ = HIDDEN_BUS.set(address);
        // SAFETY: there are no other threads yet.
        unsafe { std::env::remove_var(BUS) };
    }
}

/// The variable that child processes need, if `hide_session_bus` has taken it away.
pub fn session_bus() -> Option<(&'static str, &'static OsString)> {
    HIDDEN_BUS.get().map(|address| (BUS, address))
}

/// Makes the program outlive us and gives it what `hide_session_bus` has taken away. It
/// uses the proxy of the settings as they are now.
pub fn detach(command: &mut Command) -> &mut Command {
    Config::load().proxy.apply(command);
    command.envs(session_bus()).current_dir(xdg::home());
    // SAFETY: `setsid` is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            let _ = rustix::process::setsid();
            Ok(())
        })
    }
}

/// Starts a program that outlives us, without leaving a zombie behind.
pub fn spawn<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> io::Result<()> {
    let (program, rest) = args.split_first().ok_or(io::ErrorKind::InvalidInput)?;
    let mut command = Command::new(program);
    command.args(rest).stdin(Stdio::null());
    let mut child = detach(&mut command).spawn()?;
    std::thread::Builder::new().stack_size(32 * 1024).spawn(move || child.wait())?;
    Ok(())
}

/// Icon themes in the order they are searched. The first holds folders in the accent
/// colour, the second is ours.
const THEMES: [&str; 4] = [look::ICONS, "RDE", "hicolor", "Adwaita"];

/// Looks up the icon of a program, preferring the size closest above `size`.
pub fn find_icon(name: &str, size: u32) -> Option<PathBuf> {
    find_icon_in("apps", name, size)
}

/// `group` is a folder of the icon theme such as `places` or `mimetypes`.
pub fn find_icon_in(group: &str, name: &str, size: u32) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return path.exists().then(|| path.into());
    }
    let sizes = [size, 24, 32, 48, 64, 128, 256, 16];
    let bases = xdg::data_dirs();
    for theme in THEMES {
        for theme in bases.iter().map(|base| base.join("icons").join(theme)) {
            if !theme.is_dir() {
                continue;
            }
            let directories = std::iter::once("scalable".to_string())
                .chain(sizes.iter().map(|s| format!("{s}x{s}")));
            for directory in directories {
                for extension in ["svg", "png"] {
                    let file = theme.join(&directory).join(format!("{group}/{name}.{extension}"));
                    if file.exists() {
                        return Some(file);
                    }
                }
            }
        }
    }
    for base in bases {
        for extension in ["svg", "png"] {
            let file = base.join(format!("pixmaps/{name}.{extension}"));
            if file.exists() {
                return Some(file);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::find;

    const ENTRY: &str = "# c\n[Desktop Entry]\nType=Application\nName=Editor\nName[pt]=Editor PT\n\
        Name[pt_BR]=Editor BR\nExec=edit --title \"a \\\\\"b\" %F\nCategories=Utility;Text;\n\
        Icon=edit\n[Desktop Action new]\nName=New\nExec=other\n";

    #[test]
    fn localized_names() {
        let name = |code| parse("e", ENTRY, find(code)).unwrap().name;
        assert_eq!(name("pt_BR"), "Editor BR");
        assert_eq!(name("de"), "Editor");
    }

    #[test]
    fn rejects_non_applications() {
        let en = find("en");
        assert!(parse("x", "[Desktop Entry]\nType=Link\nName=a\nExec=b", en).is_none());
        assert!(parse("x", "[Desktop Entry]\nType=Application\nName=a", en).is_none());
        let other = "[Desktop Entry]\nType=Application\nName=a\nExec=b\nOnlyShowIn=KDE;";
        assert!(parse("x", other, en).unwrap().hidden);
    }

    #[test]
    fn exec_arguments() {
        let mut app = parse("e", ENTRY, find("en")).unwrap();
        let files = ["/tmp/a b".into(), "/tmp/$(c)".into()];
        assert_eq!(
            command_line(&app, &files),
            ["edit", "--title", "a \"b", "/tmp/a b", "/tmp/$(c)"]
        );
        app.exec = "run %i --name=%c 100%% %u %k".into();
        assert_eq!(command_line(&app, &[]), ["run", "--icon", "edit", "--name=Editor", "100%", ""]);
    }
}
