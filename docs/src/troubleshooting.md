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

**Settings says that your account may not change the network.**
`addgroup NAME plugdev`, then log in again.

**There is no button for the network in the panel.**
It needs NetworkManager: `doas rde-setup --network`, then restart. It can also be switched off
in Settings, Panel.

**Wi-Fi finds no networks.**
The computer may need firmware; `dmesg | grep firmware` names the missing file. The packages
start with `linux-firmware-`. A key or switch on the computer can also turn Wi-Fi off;
Settings, Network says so.

**There is no button for Bluetooth.**
Run `doas rde-setup --bluetooth`. If Settings, Bluetooth then finds no adapter, its firmware
may be missing: try `linux-firmware-qca`, `linux-firmware-rtl_bt` or `linux-firmware-ar3k`.

**A film stutters or does not play.**
If a part is missing, the player says which. If it stutters, the processor is too slow for this
film; try one with a smaller picture, or in H.264 instead of H.265 or AV1.

**Remote login does not work.**
Settings, Remote login shows the address. Both computers have to be in the same network. On the
live CD a new password has to be chosen first.

**The picture while starting is missing, or the computer hangs behind it.**
Press Esc to see the messages. To start without it, remove `splash` from the kernel options
in the boot menu (press `e` in GRUB). `rde-setup --undo` turns it off, together with the
login screen.

**The lock does not accept the password.**
Look at the keyboard layout; Super+Space changes it. Otherwise press Ctrl+Alt+F1, log in
there, and run `loginctl terminate-user $USER`. This ends all your programs. Then log in
again. To do without the lock, set `lock = false` under `[power]` in
`~/.config/rusted-de/config.toml`.

**The screen switches off although it should not.**
Settings, Power, "Switch the screen off after".

**The brightness keys do nothing.**
They work if there is something in `/sys/class/backlight`. Some old laptops change the
brightness without telling the system, and monitors of desktop computers have their own
buttons.

**All settings are back to their defaults.**
There may be a mistake in `~/.config/rusted-de/config.toml`; `session.log` says where. If
a program has saved settings since, your old file is `config.toml.broken`.

**A Flatpak program does not appear in the menu.**
Log out and in once after installing the package `flatpak`.

**Pictures have no preview.**
Previews show PNG, JPEG, GIF, WebP and BMP up to 40 MB, in the icon view only.

## What is missing

There are no tray icons, no printer setup, no settings for VPNs and no graphical installer. The
panel is on one screen only. Files cannot open archives.
