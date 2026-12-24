# Architecture

## Processes

After login these run all the time:

| Process | Why | Started by |
|---|---|---|
| `greetd` | Login | OpenRC |
| `elogind` | Sessions, access to devices, power | OpenRC |
| `dbus-daemon` (system) | Needed by elogind and polkit | OpenRC |
| `polkitd` | Decides who may change the system | OpenRC |
| `udevd` | Device names | OpenRC |
| `NetworkManager`, `iwd` | Network, if `rde-setup --network` was used | OpenRC |
| `bluetoothd` | Only with `rde-setup --bluetooth`; on the live CD only if there is an adapter | OpenRC |
| `rde-session` | Starts and ends the rest; sleeps otherwise | greetd |
| `dbus-daemon` (session) | Notifications, single panel | `rde-session` |
| `labwc` | Compositor | `rde-session` |
| `pipewire`, `wireplumber`, `pipewire-pulse` | Sound | `rde-session` |
| `rde-panel` | Panel, menu, notifications | `rde-session` |
| `rde-polkit-agent` | Listens for password requests | `rde-session` |

Everything else exists only while its window is open. Waiting processes block in the
kernel. The panel wakes up once a minute for the clock; there are no other timers. The
compositor tells it when nobody has used the computer for a while, and elogind when it is
about to sleep.

## Memory

Measured on the live CD of version 0.4.0 in a virtual machine with 512 MB, at
1024×768 without a graphics driver:

| State | Used, as shown by `free` |
|---|---|
| Desktop without open windows, including the kernel and all services | 77 MB |
| Files, Terminal and Settings open | 91 MB |

Version 0.3.0 needs 75 MB and 89 MB in the same test, and version 0.1.0 needed 72 MB and
83 MB. NetworkManager is the difference to 0.3.0. While the screen is locked, `rde-lock`
takes another 12 MB. With nothing to do, the panel wakes up about twice a minute.

A film takes more: `rde-video` holds 85 to 100 MB. On one core of a Xeon at 2.1 GHz, H.264
with 480 lines needs 40 to 50% and with 720 lines 55 to 70%, more in full screen.

Share of each process (PSS): labwc 58 MB, panel 12 MB, wireplumber 7 MB, polkit agent
4 MB, pipewire 4 MB, pipewire-pulse 2 MB, `rde-session` and D-Bus 1 MB. `dconf-service`
(1 MB) runs until the end of a session in which the look was changed, the first one
included. An open program takes about 12 MB. PSS contains files that the kernel can drop
when memory is short, so the sum is larger than what `free` counts. Bigger screens need
more, mostly in labwc.

## Crates

| Crate | Content |
|---|---|
| `rde-common` | Configuration, `.desktop` and MIME files, languages, compositor settings |
| `rde-ui` | Shared Slint widgets, theme, icons; build helper for translations |
| `rde-layer` | Lets Slint draw layer-shell surfaces and the lock |
| `rde-session` | Session supervisor and wrapper for the login screen |
| `rde-greeter` | Login screen |
| `rde-lock` | Locks the screen |
| `rde-panel` | Panel, menu, calendar, network, Bluetooth, notifications, battery, sleep and brightness |
| `rde-connect` | Talks to NetworkManager and BlueZ, for the panel and the settings |
| `rde-polkit-agent` | Agent, and the password dialog as a second process |
| `rde-files`, `rde-terminal`, `rde-settings` | The programs |
| `rde-apps` | Ten small programs in one binary: calculator, text editor, image viewer, screenshot, characters, on-screen keyboard, magnifier, software, logs, services |
| `rde-video` | Video player |
| `rde-keys` | What the keys of a layout produce, for keyboards on the screen |
| `rde-picture` | Writes PNG, and decodes pictures with limits for size and memory |
| `rde-services` | Reads what OpenRC knows, and `rde-rc` |
| `rde-admin`, `rde-users`, `rde-packages`, `rde-rc` | The only code that runs as root |

## Decisions

**labwc is the compositor.** It is small, mature and does its job without a graphics
card. `rde-common` writes its configuration from ours, so there is one place for
settings. `SIGHUP` makes it read the files again.

**The panel has its own Slint platform.** Panels need the layer-shell protocol, which
Slint's window backends do not offer. `rde-layer` implements Slint's `Platform` on top
of smithay-client-toolkit: shared memory buffers, damage tracking, and one `poll` that
sleeps until there is an event or timer. Popups are separate surfaces that are
destroyed when they close, and the plain background is a single-pixel buffer that
costs no memory.

**The software renderer draws everything.** Linking OpenGL would load a driver into
every program. For flat interfaces the processor is fast enough.

**Small programs share one binary.** Slint, fonts and the renderer are most of every
program. `rde-apps` picks the program by the name it was started with, and creates only
the window of that one.

**The panel draws the wallpaper.** A thread decodes the picture once, scales it to the
screen and writes it into shared memory; then both the decoded copy and our mapping are
freed. Only the compositor keeps it.

**The lock shares its parts with the login screen.** Both take the clock, the card for the
password and the keyboard from `rde-ui`. The panel only starts `rde-lock`; nothing of it
runs before.

**`grim` takes the pictures of the screen.** It is small and knows every pixel format of the
compositor. `rde-screenshot` does the rest. The area is chosen on a finished picture, so
open menus stay in it.

**labwc magnifies.** It draws the lens anyway while it puts the picture together. It can only be
told by keys, so our bar presses keys that no keyboard has.

**NetworkManager looks after the network, iwd after Wi-Fi.** NetworkManager alone would need
`wpa_supplicant`, which is larger, and iwd alone knows nothing of cables. `rde-connect` waits
for its signals and never asks at intervals. The strength of networks is only followed while
the list is open.

**The video player is a program of its own.** GStreamer would make the small programs slower to
start. It hands over pictures that already have the size of the window, so nothing is scaled
twice, and it leaves pictures out when the processor cannot keep up. The panel keeps the screen
on for it through `org.freedesktop.ScreenSaver`, which browsers use as well.

**The proxy is passed on as variables.** Most programs know `http_proxy`. The panel, Files and
the menu set the variables for each program they start, so a change counts at once.

**The on-screen keyboard sends keys, not text.** It gives the compositor the same layout
the user has and then sends key codes, so shortcuts work. The character picker instead
sends a temporary layout that contains just the wanted characters. In the login screen,
where cage allows no such surfaces, the keyboard is part of the window.

**Software has no service.** Services for apk exist, but they keep running. Here `pkexec`
starts `rde-packages` for one task. Flatpak has its own helper, which D-Bus starts for
system-wide changes. Catalogues are read as a stream into a small index.

**Plymouth is started by our own service.** The plugin for OpenRC would start it for
everybody who has it installed; ours obeys the kernel option `splash`. On installed systems
the picture appears only after the initramfs, because Alpine's `mkinitfs` has no place for
Plymouth. The question for the password of an encrypted disk therefore stays plain text.

**The terminal draws one picture per row.** `alacritty_terminal` runs the emulation
and reports which rows changed; only those are painted and copied again.

**The password dialog is separate.** The agent registers for the login session and
holds no graphics code in memory. On a request it starts itself again as a dialog,
which ends after the answer. Passwords go through a pipe to polkit's own
`polkit-agent-helper-1` and are neither stored nor logged.

**`elogind` replaces `seatd`.** polkit needs sessions to know who sits in front of the
computer. elogind provides them, creates `XDG_RUNTIME_DIR` and handles sleep, so one
service does the work of several.

**The login screen runs in `cage`.** greetd starts `rde-session --greeter`, which runs
cage with one window. Both end after the login. cage cannot change its keyboard
layout, so choosing another one starts it again.

## Security

`rde-admin`, `rde-users`, `rde-packages` and `rde-rc` are small on purpose. Each accepts a handful of
commands. Every argument has to match
a strict pattern; zone and layout names must also exist in their system directory.
They run no shell, ignore the environment, and never open a path given by the caller.
polkit lets only active local users ask, and only administrators confirm.

`rde-users` reads passwords from standard input, because everybody can see the arguments
of a program. It only touches user numbers from 1000 to 59999, always leaves one
administrator, and deletes a home folder only if that is a real folder in `/home` that
belongs to the user, with nothing mounted inside.

`rde-rc` accepts only services that exist in `/etc/init.d`, and refuses to stop or switch off what
the desktop needs. It allows logins with SSH only after it has written a file that forbids
`root` and empty passwords, and on the live CD only after the known password has been changed.

`rde-lock` uses the Wayland protocol `ext-session-lock`. The compositor hides the session as
soon as the lock is there and shows it again only when the lock says so, which happens in one
place: after PAM has accepted the password. If the window crashes, the screens stay hidden and
a second small process starts it again. It has no root rights; PAM's own `unix_chkpwd` compares
the password. Only shortcuts for volume, brightness and the keyboard layout work while the
screen is locked. Before sleeping, the panel holds elogind back until the screen is locked, for
as long as elogind lets it (5 seconds by default). A text login with Ctrl+Alt+F1 stays
possible and asks for a password as well.

`rde-packages` takes plain package names only: no files, addresses, versions or options. It
uses the repositories that are set up, always with signatures, and refuses changes that
would remove parts of the system or the desktop. Still, installing a package means trusting
it with the whole computer.

The panel treats notifications as untrusted: markup is removed, sizes are limited and
pictures are checked against their stated size.
