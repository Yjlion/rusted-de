//! What `rde-packages` and the software program both need to know about apk.

/// Without these the computer does not start, or the desktop is gone.
const NEEDED: [&str; 24] = [
    "alpine-base",
    "alpine-baselayout",
    "alpine-keys",
    "alpine-release",
    "apk-tools",
    "busybox",
    "cage",
    "dbus",
    "elogind",
    "eudev",
    "flatpak",
    "greetd",
    "grub",
    "labwc",
    "libapk",
    "linux-pam",
    "mkinitfs",
    "musl",
    "musl-utils",
    "openrc",
    "polkit-elogind",
    "rusted-de",
    "syslinux",
    "udev-init-scripts",
];

/// Whether only somebody who knows what they are doing should remove it, in a terminal.
pub fn needed(package: &str) -> bool {
    NEEDED.contains(&package)
        || package.starts_with("rde-")
        || package.starts_with("rusted-de-")
        // Kernels, but not their documentation or headers.
        || ["linux-lts", "linux-stable", "linux-virt", "linux-edge"].contains(&package)
}

/// A plain package name: no path, address, version, tag or option.
pub fn valid_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "+._-".contains(c))
        // apk would take it for a file.
        && !name.ends_with(".apk")
}

/// What apk is going to do, as `apk --simulate` tells it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub installed: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

impl Plan {
    pub fn parse(output: &str) -> Self {
        let mut plan = Self::default();
        for line in output.lines() {
            // (12/34) Installing htop (3.5.3-r0)
            let Some((counter, rest)) = line.trim().split_once(") ") else { continue };
            let numbers = counter.strip_prefix('(').and_then(|c| c.split_once('/'));
            let digits = |s: &str| s.trim().bytes().all(|b| b.is_ascii_digit());
            if !numbers.is_some_and(|(a, b)| digits(a) && digits(b)) {
                continue;
            }
            let mut words = rest.split_whitespace();
            let (Some(verb), Some(name)) = (words.next(), words.next()) else { continue };
            let list = match verb {
                "Installing" => &mut plan.installed,
                "Purging" => &mut plan.removed,
                _ => &mut plan.changed,
            };
            list.push(name.into());
        }
        plan
    }

    /// The first package that must not go.
    pub fn harms(&self) -> Option<&str> {
        self.removed.iter().map(String::as_str).find(|name| needed(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for name in ["htop", "gtk+3.0", "py3-foo", "libstdc++", "7zip", "R", "a_b"] {
            assert!(valid_name(name), "{name}");
        }
        for name in [
            "",
            "-v",
            "--root=/tmp",
            "/tmp/x.apk",
            "x.apk",
            "../x",
            "a/b",
            "a=1",
            "a>1",
            "a~1",
            "a@edge",
            "!a",
            "so:libc.so",
            "cmd:sh",
            "a b",
            "a\n",
            "a;id",
            "http://x",
            ".virtual",
            "ä",
            &"a".repeat(129),
        ] {
            assert!(!valid_name(name), "{name:?}");
        }
    }

    #[test]
    fn plans() {
        let plan = Plan::parse(
            "(1/4) Purging htop (3.5.3-r0)\n( 2/4) Installing a-b (1-r0)\n\
             (3/4) Upgrading busybox (1.38.0-r9 -> 1.38.0-r13)\n(x) Purging musl (1)\n\
             OK: 8993 KiB in 19 packages\n",
        );
        assert_eq!(plan.removed, ["htop"]);
        assert_eq!(plan.installed, ["a-b"]);
        assert_eq!(plan.changed, ["busybox"]);
        assert_eq!(plan.harms(), None);
        assert_eq!(Plan::parse("(1/1) Purging rde-panel (0.1.0-r0)").harms(), Some("rde-panel"));
        assert!(needed("linux-lts") && !needed("linux-firmware-amd") && needed("musl"));
    }
}
