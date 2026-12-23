//! What `rde-users` and the settings program both need to know about accounts.

use std::fmt;

/// People, as opposed to services. The same range as BusyBox `adduser` uses.
pub const IDS: std::ops::Range<u32> = 1000..60000;
/// Its members may change the system.
pub const ADMINS: &str = "wheel";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub full_name: String,
    pub home: String,
    pub admin: bool,
}

/// Why something was not done. The number is the exit code, so that the settings can say it
/// in the user's language.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
pub enum Refusal {
    /// The name is taken.
    Exists = 10,
    /// No such person, or it is a service.
    Unknown = 11,
    /// Nobody would be left who may change the system.
    LastAdmin = 12,
    Yourself = 13,
    /// Programs of this user are running.
    LoggedIn = 14,
    /// `/home/NAME` is there already, or is not what it should be.
    Home = 15,
    BadPassword = 16,
}

impl Refusal {
    pub const ALL: [Self; 7] = [
        Self::Exists,
        Self::Unknown,
        Self::LastAdmin,
        Self::Yourself,
        Self::LoggedIn,
        Self::Home,
        Self::BadPassword,
    ];

    pub fn from_code(code: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|refusal| *refusal as i32 == code)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Exists => "this name is taken",
            Self::Unknown => "there is no such user",
            Self::LastAdmin => "this is the last administrator",
            Self::Yourself => "you cannot remove yourself",
            Self::LoggedIn => "this user is logged in",
            Self::Home => "there is something wrong with the home folder",
            Self::BadPassword => "this password is not possible",
        })
    }
}

/// Lower-case letters, digits, `-` and `_`, as `adduser` and every other program accept.
pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c))
}

/// Colons and commas separate the fields of `/etc/passwd`.
pub fn valid_full_name(name: &str) -> bool {
    name.len() <= 200 && !name.chars().any(|c| c.is_control() || ":,".contains(c))
}

pub fn valid_password(password: &str) -> bool {
    (1..=256).contains(&password.len()) && !password.chars().any(char::is_control)
}

/// People from the text of `/etc/passwd` and `/etc/group`.
pub fn parse(passwd: &str, group: &str) -> Vec<User> {
    let admins: Vec<&str> = group
        .lines()
        .find_map(|line| line.strip_prefix(ADMINS)?.strip_prefix(':'))
        .and_then(|line| line.rsplit(':').next())
        .map(|members| members.split(',').collect())
        .unwrap_or_default();
    passwd
        .lines()
        .filter_map(|line| {
            let [name, _, uid, _, gecos, home, _] =
                <[&str; 7]>::try_from(line.split(':').collect::<Vec<_>>()).ok()?;
            let uid = uid.parse().ok().filter(|uid| IDS.contains(uid))?;
            let full_name = gecos.split(',').next().unwrap_or_default();
            Some(User {
                name: name.into(),
                uid,
                full_name: full_name.into(),
                home: home.into(),
                admin: admins.contains(&name),
            })
        })
        .collect()
}

pub fn list() -> Vec<User> {
    let read = |file| std::fs::read_to_string(file).unwrap_or_default();
    parse(&read("/etc/passwd"), &read("/etc/group"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for name in ["anna", "_x", "a-b_c9"] {
            assert!(valid_name(name), "{name}");
        }
        for name in ["", "Anna", "9a", "-a", "a b", "a:b", "a/b", "..", "ä", "a\n", "a$", "a.b"] {
            assert!(!valid_name(name), "{name:?}");
        }
        assert!(!valid_name(&"a".repeat(33)));
        assert!(valid_full_name("Anna Müller-Lüdenscheidt") && valid_full_name(""));
        assert!(!valid_full_name("a:b") && !valid_full_name("a,b") && !valid_full_name("a\nb"));
        assert!(valid_password("a:b ü") && !valid_password("") && !valid_password("a\nroot:x"));
    }

    #[test]
    fn people() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nanna:x:1000:1000:Anna A,,,:/home/anna:/bin/sh\n\
                      ben:x:1001:1001::/home/ben:/bin/sh\nnobody:x:65534:65534:nobody:/:/sbin/nologin\n\
                      broken:x:1002\n";
        let users = parse(passwd, "wheel:x:10:root,anna\nwheels:x:11:ben\n");
        assert_eq!(users.len(), 2);
        assert_eq!((users[0].full_name.as_str(), users[0].admin), ("Anna A", true));
        assert!(!users[1].admin);
        assert!(!parse(passwd, "").iter().any(|user| user.admin));
    }

    #[test]
    fn codes() {
        for refusal in Refusal::ALL {
            assert_eq!(Refusal::from_code(refusal as i32), Some(refusal));
        }
        assert_eq!(Refusal::from_code(1), None);
    }
}
