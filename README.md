# Rusted DE

A very lightweight desktop for old computers, running on Alpine Linux.

[Website](https://yjlion.github.io/rusted-de/) ·
[Documentation](https://yjlion.github.io/rusted-de/docs/) ·
[Live CD](https://github.com/Yjlion/rusted-de/releases)

![The desktop with the file manager and a terminal](screenshots/desktop.png)

- Panel with menu, notifications, calendar, network, Bluetooth, volume and battery
- File manager, terminal, settings, login screen and screen lock
- Video player, text editor, image viewer, calculator, screenshots, on-screen keyboard,
  magnifier, software, logs and services
- About 77 MB of memory in use after login, kernel and services included
  ([measurements](docs/src/architecture.md#memory))
- Programs use memory only while they are open; few background services
- Draws with the processor, so it needs no working graphics driver
- English, German, Spanish, French, Brazilian Portuguese, Russian, Chinese, Japanese,
  Hebrew and Yiddish, the last two laid out from right to left
- No systemd: OpenRC, elogind, greetd, polkit, PipeWire and the labwc compositor

This is an early version. So far it has only been tested in virtual machines, not on real
old computers. Reports are very welcome.

## Trying it

Download the live CD from the [releases](https://github.com/Yjlion/rusted-de/releases)
and [write it to a USB stick](docs/src/live-cd.md). It does not touch your hard disk.

## Installing

On Alpine Linux 3.25 for x86_64, as root:

```sh
wget -P /etc/apk/keys https://yjlion.github.io/rusted-de/keys/rusted-de.rsa.pub
echo https://yjlion.github.io/rusted-de/alpine/v3.25 >> /etc/apk/repositories
setup-apkrepos -c
apk update
apk add rusted-de
rde-setup
```

`rde-setup` turns the login screen on and needs a normal user besides root. Details:
[Installing](docs/src/install.md).

## Building

With Docker on any Linux system:

```sh
tools/dev cargo build          # the programs
tools/dev packaging/build      # the packages
iso/build && iso/run           # the live CD, started in QEMU
```

See [Building](docs/src/building.md), [Architecture](docs/src/architecture.md) and
[Contributing](docs/src/contributing.md). Corrections to the
[translations](docs/src/translating.md) are especially welcome.

## License

[GPL-3.0-only](LICENSE)
