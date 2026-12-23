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
| `rde-session` | Starts and ends the rest; sleeps otherwise | greetd |
| `dbus-daemon` (session) | Notifications, single panel | `rde-session` |
| `labwc` | Compositor | `rde-session` |
| `pipewire`, `wireplumber`, `pipewire-pulse` | Sound | `rde-session` |
| `rde-panel` | Panel, menu, notifications | `rde-session` |
| `rde-polkit-agent` | Listens for password requests | `rde-session` |

Everything else exists only while its window is open. Waiting processes block in the
kernel. The panel wakes up once a minute for the clock; there are no other timers.

## Memory

Measured on the live CD of version 0.1.0 in a virtual machine with 512 MB, at
1024×768 without a graphics driver:

| State | Used, as shown by `free` |
|---|---|
| Desktop without open windows, including the kernel and all services | 71 MB |
| Files, Terminal and Settings open | 86 MB |

Share of each process (PSS): labwc 54 MB, panel 11 MB, wireplumber 7 MB, polkit agent
4 MB, pipewire 3 MB, pipewire-pulse 2 MB, `rde-session` and D-Bus 1 MB. An open program
takes about 12 MB. PSS contains files that the kernel can drop when memory is short, so
the sum is larger than what `free` counts. Bigger screens need more, mostly in labwc.

## Crates

| Crate | Content |
|---|---|
| `rde-common` | Configuration, `.desktop` and MIME files, languages, compositor settings |
| `rde-ui` | Shared Slint widgets, theme, icons; build helper for translations |
| `rde-layer` | Lets Slint draw layer-shell surfaces |
| `rde-session` | Session supervisor and wrapper for the login screen |
| `rde-greeter` | Login screen |
| `rde-panel` | Panel, menu, calendar, notifications |
| `rde-polkit-agent` | Agent, and the password dialog as a second process |
| `rde-files`, `rde-terminal`, `rde-settings` | The programs |
| `rde-admin` | The only code that runs as root |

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

`rde-admin` is small on purpose. It accepts five commands. Every argument has to match
a strict pattern; zone and layout names must also exist in their system directory. It
runs no shell, ignores the environment, and never opens a path given by the caller.
polkit lets only active local users ask, and only administrators confirm.

The panel treats notifications as untrusted: markup is removed, sizes are limited and
pictures are checked against their stated size.
