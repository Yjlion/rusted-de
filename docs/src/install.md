# Installing

You need **Alpine Linux 3.25** on an **x86_64** computer. To look at the desktop
first without installing anything, use the [live CD](live-cd.md).

## On an existing Alpine system

Run these commands as root.

1. Trust the key of the repository and add it. The desktop also needs Alpine's
   `community` repository.

   ```sh
   wget -P /etc/apk/keys https://yjlion.github.io/rusted-de/keys/rusted-de.rsa.pub
   echo https://yjlion.github.io/rusted-de/alpine/v3.25 >> /etc/apk/repositories
   setup-apkrepos -c
   ```

   If `setup-apkrepos -c` asks for a mirror, press Enter.

2. Install the desktop.

   ```sh
   apk update
   apk add rusted-de
   ```

3. Create a user, if there is none besides root. Members of `wheel` may change
   system settings after typing their password.

   ```sh
   adduser anna
   addgroup anna wheel
   ```

4. Turn the desktop on. Installing the packages does not change how the computer
   starts; this command does.

   ```sh
   rde-setup
   ```

   The login screen appears. Useful options:

   | Option | Meaning |
   |---|---|
   | `--network` | Installs NetworkManager and lets it take care of cables and Wi-Fi, so that the panel and Settings can change them. Counts from the next restart. The old name `--wifi` still works |
   | `--bluetooth` | Installs what Bluetooth needs and turns it on |
   | `--language de` | Language of the login screen |
   | `--keyboard us,il` | Keyboard layouts on the login screen and for new users |
   | `--splash` | Shows a picture while the computer starts and stops. Adds `quiet splash` to the kernel options of GRUB or syslinux |
   | `--no-start` | Waits for the next restart |
   | `--undo` | Returns to the text login, and to the network as it was |

## Optional packages

| Package | What for |
|---|---|
| `rusted-de-fonts-cjk` | Chinese and Japanese characters (16 MB) |
| `rde-video` | The video player, with decoders (about 90 MB) |
| `openssh` | Logging in from other computers; off until you allow it in Settings, Remote login |
| `udisks2` | USB sticks and memory cards in the file manager |
| `xwayland` | Older programs that only know X11 |
| `mesa-dri-gallium` | Drawing with the graphics card |
| a web browser | For example `firefox-esr`, or `netsurf` on very small machines |

Flatpak and the portals it needs come with `rde-software`. To do without them, install
the programs you want one by one instead of `rusted-de`.

## Only some of the programs

Every program is a package of its own and also runs in other Wayland desktops:
`rde-files`, `rde-terminal`, `rde-settings`, `rde-panel`, `rde-greeter`, `rde-lock`,
`rde-polkit-agent`, `rde-software`. `rde-apps` holds the calculator, text editor, image
viewer, screenshot, characters, on-screen keyboard, magnifier, logs and services.
`rde-video` is the video player. `rde-artwork` holds icons, pointers and
wallpapers, `rde-plymouth` the picture while starting.

## Updating and removing

Updates come with `apk upgrade`. Coming from 0.3.0 or older: the network stays as it is, but
Settings can change it only after `doas rde-setup --network` and a restart, and the video
player needs `apk add rde-video`. To remove everything:

```sh
rde-setup --undo
apk del rusted-de
```

Your own settings stay in `~/.config/rusted-de`.
