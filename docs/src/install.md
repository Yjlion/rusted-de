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
   | `--wifi` | Installs and sets up `iwd`, so that Settings can manage Wi-Fi |
   | `--language de` | Language of the login screen |
   | `--keyboard us,il` | Keyboard layouts on the login screen and for new users |
   | `--no-start` | Waits for the next restart |
   | `--undo` | Returns to the text login |

## Optional packages

| Package | What for |
|---|---|
| `rusted-de-fonts-cjk` | Chinese and Japanese characters (16 MB) |
| `udisks2` | USB sticks and memory cards in the file manager |
| `swaybg` | A picture as desktop background |
| `xwayland` | Older programs that only know X11 |
| `mesa-dri-gallium` | Drawing with the graphics card |
| a web browser | For example `firefox-esr`, or `netsurf` on very small machines |

Alpine has no text editor with a window installed by default. `mousepad` is a small
one.

## Only some of the programs

Every program is a package of its own and also runs in other Wayland desktops:
`rde-files`, `rde-terminal`, `rde-settings`, `rde-panel`, `rde-greeter`,
`rde-polkit-agent`.

## Updating and removing

Updates come with `apk upgrade`. To remove everything:

```sh
rde-setup --undo
apk del rusted-de
```

Your own settings stay in `~/.config/rusted-de`.
