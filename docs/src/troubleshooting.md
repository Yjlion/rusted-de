# Problems and answers

First look at the messages of the desktop: `~/.local/state/rusted-de/session.log`.

**The screen stays black after `rde-setup`.**
Press Ctrl+Alt+F1 for a text login. Check that the services run: `rc-status`. Then
look at `/var/log/messages`. `rde-setup --undo` returns to the text login.

**"XDG_RUNTIME_DIR is not set".**
`elogind` is not running: `rc-service elogind start`.

**Drawing is slow.**
By default the processor draws, because that works everywhere. If your graphics card
has a working driver, install `mesa-dri-gallium` and turn on Settings, Display, "Draw
with the graphics card". If the desktop does not start any more, set `gpu = false` in
`~/.config/rusted-de/config.toml` from a text login.

**No sound.**
Settings, Sound shows the devices. If there are none, `apk add alsa-utils` and look at
the output of `aplay -l`. Newer laptops need the package `sof-firmware`.

**Chinese or Japanese names are empty.**
`apk add rusted-de-fonts-cjk`

**Password questions never appear.**
The program needs polkit: `rc-service polkit status`. Only members of `wheel` can
answer: `addgroup NAME wheel`, then log in again.

**Wi-Fi says that your account may not change it.**
`addgroup NAME netdev`, then log in again.

**The picture while starting is missing, or the computer hangs behind it.**
Press Esc to see the messages. To start without it, remove `splash` from the kernel options
in the boot menu (press `e` in GRUB). `rde-setup --undo` turns it off, together with the
login screen.

**A Flatpak program does not appear in the menu.**
Log out and in once after installing the package `flatpak`.

**Pictures have no preview.**
Previews show PNG, JPEG, GIF, WebP and BMP up to 40 MB, in the icon view only.

## What is missing

Version 0.1 has no screen lock, tray icons, Bluetooth, printer setup or graphical
installer. The screen does not switch off by itself.
