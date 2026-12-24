# Configuration

Everything is in one file, `~/.config/rusted-de/config.toml`. Settings writes it, you
can edit it too, and running programs notice the change. A missing or wrong value
falls back to its default. When a program changes a file with a mistake in it, the old one
is kept as `config.toml.broken`. If you have no such file,
`/etc/rusted-de/config.toml` is read instead; the login screen always uses that one.

```toml
language = "de"                 # empty: follows LANG

[appearance]
theme = "dark"                  # or "light"
accent = "#c8553d"
font_size = 14                  # pixels
background = "#2f4550"
wallpaper = "/home/anna/Pictures/hill.jpg"   # empty: only the colour

[panel]
position = "bottom"             # or "top"
height = 34
clock_24h = true
do_not_disturb = false
favorites = ["rde-files", "rde-terminal"]    # names of .desktop files
keyboard_button = false         # opens the on-screen keyboard
network_button = true           # needs NetworkManager
bluetooth_button = true         # only shown if the computer has Bluetooth

[input]
layouts = ["us(intl)", "il"]    # XKB layout, with a variant in brackets
repeat_delay = 500              # milliseconds
repeat_rate = 30                # per second
pointer_speed = 0.0             # -1.0 to 1.0
natural_scroll = false
tap_to_click = true
left_handed = false

[power]
screen_off = 10                 # minutes without use; 0: never
lock = true                     # password after sleeping and after the screen was off

[magnifier]
scale = 2.0                     # 1.5 to 8.0 in steps of 0.5
width = 480                     # of the lens, in pixels
height = 300

[menu_bar]                      # shown when the program starts
files = true
editor = true
video = true
logs = true
terminal = false
viewer = false
services = false

[proxy]
mode = "inherit"                # or "none", "manual"
http = "proxy.example:3128"     # the addresses count for "manual"
https = ""
all = ""                        # for everything else, such as socks5://…
exceptions = "localhost,127.0.0.1"

[terminal]
font_size = 14
scrollback = 2000               # lines per tab

[files]
show_hidden = false
grid = false

[display]
gpu = false                     # true: draw with the graphics card
outputs = ["--output VGA-1 --on --mode 1024x768 --scale 1"]  # wlr-randr
```

## Files the desktop writes

| Path | Content |
|---|---|
| `~/.config/rusted-de/labwc/` | Settings for the compositor, made from `config.toml`. Changes here are lost |
| `~/.config/mimeapps.list` | Default programs |
| `~/.local/state/rusted-de/session.log` | Messages of the current login |
| `~/.local/share/icons/RDE-accent/` | Folder icons in your accent colour |
| `~/.config/gtk-3.0/`, `~/.config/gtk-4.0/` | `rde.css` with your accent colour, one line in `gtk.css` that loads it, and dark mode, icons and pointer in `settings.ini`. Other lines stay as they are |
| `~/.cache/rusted-de/software/` | Lists of programs. Can be deleted |
| `/etc/plymouth/plymouthd.conf` | Written by `rde-setup --splash`; the old file is kept beside it |
| `/var/lib/greetd/rusted-de.toml` | Last user, language and layout of the login screen |
| `/etc/rusted-de/config.toml` | Settings for new users and the login screen, and the proxy for installing software |
| `/etc/ssh/sshd_config.d/rusted-de.conf` | Written when logging in from other computers is allowed: no `root`, no empty passwords |
| `/etc/NetworkManager/conf.d/rusted-de.conf`, `/etc/iwd/main.conf` | Written by `rde-setup --network`; `--undo` brings the old state back |
| `/etc/greetd/config.toml` | Written by `rde-setup`; the old file is kept as `config.toml.before-rusted-de` |

## Administrator settings

Settings runs `/usr/libexec/rde-admin` through polkit for changes to the computer. By
default a member of the group `wheel` is asked for a password, which is remembered for
a few minutes. To allow or forbid more, write a polkit rule for the action
`io.github.yjlion.RustedDE.admin`.

There are six more actions, all starting with `io.github.yjlion.RustedDE.`:

| Action | For | Asks by default for |
|---|---|---|
| `users` | Adding, changing and removing users | An administrator's password, every time |
| `own-password` | Changing your own password | Your present password |
| `packages` | Installing, updating and removing Alpine packages | An administrator's password, remembered for a few minutes |
| `refresh` | Fetching the package lists | Nothing |
| `services` | Starting, stopping and switching services | An administrator's password, remembered for a few minutes |
| `ssh` | Allowing logins from other computers | An administrator's password, remembered for a few minutes |
