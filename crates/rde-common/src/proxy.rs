//! The proxy: checked, and turned into the variables that programs look at.

use crate::desktop;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Whatever `http_proxy` and the others say when the session starts.
    #[default]
    Inherit,
    None,
    Manual,
}

/// Addresses such as `http://proxy.example:3128`; empty ones are not used.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Proxy {
    pub mode: Mode,
    pub http: String,
    pub https: String,
    /// For everything else, usually `socks5h://…`.
    pub all: String,
    /// Names and networks that are reached directly, with commas.
    pub exceptions: String,
}

pub const NAMES: [&str; 4] = ["http_proxy", "https_proxy", "all_proxy", "no_proxy"];

/// The originals of `NAMES`, because the others follow the settings.
const KEPT: [&str; 4] = ["RDE_HTTP_PROXY", "RDE_HTTPS_PROXY", "RDE_ALL_PROXY", "RDE_NO_PROXY"];

/// Completes `proxy.example:3128` to an address. `None` if it cannot be one.
pub fn address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return Some(String::new());
    }
    let (scheme, rest) = text.split_once("://").unwrap_or(("http", text));
    if !["http", "https", "socks4", "socks4a", "socks5", "socks5h"].contains(&scheme) {
        return None;
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (login, place) = match rest.rsplit_once('@') {
        Some((login, place)) => (Some(login), place),
        None => (None, rest),
    };
    if let Some(login) = login {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-._~%!*+:".contains(c);
        if login.is_empty() || !login.chars().all(plain) {
            return None;
        }
    }
    let (host, port) = place.rsplit_once(':')?;
    let host_is_fine = match host.strip_prefix('[') {
        Some(rest) => {
            let inside = rest.strip_suffix(']')?;
            inside.parse::<std::net::Ipv6Addr>().is_ok()
        }
        None => valid_host(host),
    };
    let port_is_fine = port.chars().all(|c| c.is_ascii_digit()) && port.parse::<u16>().ok()? > 0;
    (host_is_fine && port_is_fine).then(|| format!("{scheme}://{rest}"))
}

fn valid_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && !host.starts_with(['-', '.'])
        && host.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
}

/// `localhost, 192.168.0.0/16` without the spaces. `None` if something else is in it.
pub fn exceptions(text: &str) -> Option<String> {
    let entries: Vec<&str> =
        text.split([',', ' ', ';']).map(str::trim).filter(|entry| !entry.is_empty()).collect();
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._*:/[]".contains(c);
    entries
        .iter()
        .all(|entry| entry.len() <= 253 && entry.chars().all(plain))
        .then(|| entries.join(","))
}

/// Whether a password would become readable by everybody in a public file.
pub fn has_login(address: &str) -> bool {
    address.contains('@')
}

impl Proxy {
    /// Everything checked and completed, or nothing.
    pub fn valid(&self) -> Option<Self> {
        Some(Self {
            mode: self.mode,
            http: address(&self.http)?,
            https: address(&self.https)?,
            all: address(&self.all)?,
            exceptions: exceptions(&self.exceptions)?,
        })
    }

    /// The variables, in both spellings. An empty value takes one away. With `Inherit`
    /// they are the ones the session began with.
    pub fn variables(&self) -> Vec<(String, String)> {
        let values = match self.mode {
            Mode::Inherit => match std::env::var_os(KEPT[0]) {
                Some(_) => inherited(),
                // Not in a session of ours, so nobody has changed them.
                None => return Vec::new(),
            },
            Mode::None => [const { String::new() }; 4],
            // The file may have been edited by hand.
            Mode::Manual => match self.valid() {
                Some(proxy) => [proxy.http, proxy.https, proxy.all, proxy.exceptions],
                None => {
                    crate::log!("the proxy in config.toml is not valid and not used");
                    return Vec::new();
                }
            },
        };
        let both = NAMES.into_iter().zip(values).flat_map(|(name, value)| {
            [(name.to_string(), value.clone()), (name.to_uppercase(), value)]
        });
        both.collect()
    }

    /// For the programs that a process starts from now on.
    pub fn apply(&self, command: &mut std::process::Command) {
        for (name, value) in self.variables() {
            if value.is_empty() {
                command.env_remove(name);
            } else {
                command.env(name, value);
            }
        }
    }
}

/// The variables that carry what the session was started with to all its programs.
pub fn kept() -> [(String, String); 4] {
    let values = inherited();
    let mut index = 0;
    values.map(|value| {
        index += 1;
        (KEPT[index - 1].to_string(), value)
    })
}

/// What the session was started with.
pub fn inherited() -> [String; 4] {
    if std::env::var_os(KEPT[0]).is_some() {
        return KEPT.map(|name| std::env::var(name).unwrap_or_default());
    }
    NAMES.map(|name| {
        [name.to_string(), name.to_uppercase()]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            .unwrap_or_default()
    })
}

/// An address as it may be shown to somebody who looks over the shoulder.
pub fn without_password(address: &str) -> String {
    match (address.split_once("://"), address.rsplit_once('@')) {
        (Some((scheme, _)), Some((_, place))) => format!("{scheme}://…@{place}"),
        _ => address.into(),
    }
}

/// Tells programs that do not look at the variables: those that D-Bus starts, and those
/// that ask GNOME, such as Firefox.
pub fn tell(proxy: &Proxy) {
    let variables = proxy.variables();
    if !variables.is_empty() {
        let mut command = vec!["dbus-update-activation-environment".to_string()];
        command.extend(variables.iter().map(|(name, value)| format!("{name}={value}")));
        if let Err(error) = desktop::spawn(&command) {
            crate::log!("dbus-update-activation-environment: {error}");
        }
    }
    if desktop::in_path("gsettings") {
        let script = gnome(&variables).join("; ");
        if let Err(error) = desktop::spawn(&["sh", "-c", &script]) {
            crate::log!("gsettings: {error}");
        }
    }
}

/// The values have been checked, so none has a character that means something to a shell.
fn gnome(variables: &[(String, String)]) -> Vec<String> {
    let get = |name: &str| {
        let found = variables.iter().find(|(n, _)| n == name);
        found.map(|(_, value)| value.as_str()).unwrap_or_default()
    };
    let set =
        |key: &str, value: &str| format!("gsettings set org.gnome.system.proxy{key} \"{value}\"");
    let parts = [("http", "http_proxy"), ("https", "https_proxy"), ("socks", "all_proxy")];
    let mut commands = Vec::new();
    let mut any = false;
    for (kind, name) in parts {
        // Also those of the session have to be fit for a command line.
        let checked = address(get(name)).unwrap_or_default();
        let (host, port) = host_and_port(&checked).unwrap_or(("", 0));
        any |= !host.is_empty();
        commands.push(set(&format!(".{kind} host"), &format!("'{host}'")));
        commands.push(set(&format!(".{kind} port"), &port.to_string()));
    }
    let direct = exceptions(get("no_proxy")).unwrap_or_default();
    let direct: Vec<String> =
        direct.split(',').filter(|e| !e.is_empty()).map(|e| format!("'{e}'")).collect();
    if !direct.is_empty() {
        commands.push(set(" ignore-hosts", &format!("[{}]", direct.join(","))));
    }
    commands.push(set(" mode", if any { "'manual'" } else { "'none'" }));
    commands
}

/// Host and port, for programs that want them apart.
pub fn host_and_port(address: &str) -> Option<(&str, u16)> {
    let place = address.split_once("://").map_or(address, |(_, rest)| rest);
    let place = place.rsplit_once('@').map_or(place, |(_, place)| place);
    let (host, port) = place.trim_end_matches('/').rsplit_once(':')?;
    Some((host.trim_start_matches('[').trim_end_matches(']'), port.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (typed, full) in [
            ("", ""),
            (" proxy.example:3128 ", "http://proxy.example:3128"),
            ("https://10.0.0.1:8080/", "https://10.0.0.1:8080"),
            ("socks5h://[::1]:1080", "socks5h://[::1]:1080"),
            ("http://anna:pa%40ss@p:80", "http://anna:pa%40ss@p:80"),
        ] {
            assert_eq!(address(typed).as_deref(), Some(full), "{typed}");
        }
        for wrong in [
            "proxy",
            "proxy:",
            "proxy:0",
            "proxy:99999",
            "proxy:+80",
            "ftp://a:1",
            "a b:80",
            "a:80\nLD_PRELOAD=/x",
            "http://a:80/path",
            "http://:80",
            "http://@a:80",
            "http://a$(b):80",
            "http://[x]:80",
            "-a:80",
        ] {
            assert_eq!(address(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn direct_ones() {
        assert_eq!(
            exceptions("localhost, .lan;10.0.0.0/8  ::1").as_deref(),
            Some("localhost,.lan,10.0.0.0/8,::1")
        );
        assert_eq!(exceptions("a\nb=c"), None);
        assert_eq!(exceptions("a'b"), None);
    }

    #[test]
    fn variables_for_programs() {
        let mut proxy = Proxy { http: "p:1".into(), ..Proxy::default() };
        assert!(proxy.variables().is_empty());
        proxy.mode = Mode::Manual;
        let get = |proxy: &Proxy, name: &str| {
            proxy.variables().into_iter().find(|(n, _)| n == name).map(|(_, v)| v)
        };
        assert_eq!(get(&proxy, "HTTP_PROXY").as_deref(), Some("http://p:1"));
        assert_eq!(get(&proxy, "https_proxy").as_deref(), Some(""));
        proxy.mode = Mode::None;
        assert_eq!(get(&proxy, "http_proxy").as_deref(), Some(""));
        proxy = Proxy { mode: Mode::Manual, all: "x\ny".into(), ..Proxy::default() };
        assert!(proxy.variables().is_empty());
    }

    #[test]
    fn settings_of_gnome() {
        let proxy = Proxy {
            mode: Mode::Manual,
            http: "http://a:b@p.example:80".into(),
            exceptions: "localhost, *.lan".into(),
            ..Proxy::default()
        };
        let commands = gnome(&proxy.variables());
        for expected in [
            "gsettings set org.gnome.system.proxy.http host \"'p.example'\"",
            "gsettings set org.gnome.system.proxy.http port \"80\"",
            "gsettings set org.gnome.system.proxy.https host \"''\"",
            "gsettings set org.gnome.system.proxy ignore-hosts \"['localhost','*.lan']\"",
            "gsettings set org.gnome.system.proxy mode \"'manual'\"",
        ] {
            assert!(commands.iter().any(|c| c == expected), "{expected}");
        }
        assert!(gnome(&[]).last().unwrap().ends_with("\"'none'\""));
        // From the environment, where anything can be.
        let bad = gnome(&[("http_proxy".into(), "http://$(reboot):80".into())]);
        assert!(!bad.join("").contains("reboot"));
    }

    #[test]
    fn hides_passwords() {
        assert_eq!(without_password("http://a:b@p:80"), "http://…@p:80");
        assert_eq!(without_password("http://p:80"), "http://p:80");
    }

    #[test]
    fn parts() {
        assert_eq!(host_and_port("http://a:b@p.example:80"), Some(("p.example", 80)));
        assert_eq!(host_and_port("socks5://[::1]:1080"), Some(("::1", 1080)));
        assert_eq!(host_and_port(""), None);
    }
}
