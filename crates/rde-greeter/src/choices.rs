//! Who can log in, and to what.

use rde_common::desktop;
use rde_common::locale::Language;
use std::fs;

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub login: String,
    pub name: String,
}

pub fn users() -> Vec<User> {
    parse_users(
        &fs::read_to_string("/etc/passwd").unwrap_or_default(),
        &fs::read_to_string("/etc/shells").unwrap_or_default(),
    )
}

fn parse_users(passwd: &str, shells: &str) -> Vec<User> {
    let shells: Vec<&str> = shells.lines().map(str::trim).filter(|l| l.starts_with('/')).collect();
    let user = |line: &str| {
        let fields: Vec<&str> = line.split(':').collect();
        let [login, _, uid, _, gecos, _, shell] = fields[..] else { return None };
        let uid: u32 = uid.parse().ok()?;
        // `nobody` has 65534.
        if !(1000..60000).contains(&uid) || !(shells.is_empty() || shells.contains(&shell)) {
            return None;
        }
        let name = gecos.split(',').next().unwrap_or_default().trim();
        // Alpine writes this when no name was given.
        let name = if name.is_empty() || name == "Linux User" { login } else { name };
        Some(User { login: login.into(), name: name.into() })
    };
    passwd.lines().filter_map(user).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
}

pub fn sessions(language: &Language) -> Vec<Session> {
    let mut sessions: Vec<Session> = fs::read_dir("/usr/share/wayland-sessions")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_string_lossy().strip_suffix(".desktop")?.to_string();
            let app = desktop::parse(&id, &fs::read_to_string(entry.path()).ok()?, language)?;
            let command = desktop::command_line(&app, &[]);
            // Entries of removed programs may stay behind.
            let usable = !app.hidden && command.first().is_some_and(|c| desktop::in_path(c));
            usable.then_some(Session { id, name: app.name, command })
        })
        .collect();
    // Ours first.
    sessions.sort_by_key(|s| (s.id != "rusted-de", s.name.to_lowercase()));
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_only() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nann:x:1000:1000:Ann Lee,,,:/home/ann:/bin/sh\n\
                      bob:x:1001:1001:Linux User:/home/bob:/bin/ash\n\
                      git:x:1002:1002::/var/git:/usr/bin/git-shell\nnobody:x:65534:65534:nobody:/:/bin/sh\n";
        let names: Vec<String> = parse_users(passwd, "# x\n/bin/sh\n/bin/ash\n")
            .into_iter()
            .map(|u| format!("{}={}", u.login, u.name))
            .collect();
        assert_eq!(names, ["ann=Ann Lee", "bob=bob"]);
    }
}
