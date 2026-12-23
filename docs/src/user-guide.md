# Using the desktop

## The panel

From one end to the other: the menu, your favourite programs, open windows, and then
volume, keyboard layout (with more than one), notifications, battery and clock. In
Hebrew and Yiddish everything is mirrored.

- **Menu**: type to search, Enter starts the first result. The power buttons are here.
- **Clock**: opens a calendar.
- **Volume**: click for the slider, or turn the mouse wheel over the icon.
- **Bell**: past notifications and the "Do not disturb" switch.

Which programs sit on the panel is set in Settings, Panel.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Super | Menu |
| Super+Enter | Terminal |
| Super+E | Files |
| Super+I | Settings |
| Super+Space | Next keyboard layout |
| Alt+Tab | Next window |
| Alt+F4 | Close the window |
| Super+Arrow | Window to one half of the screen |
| Volume keys | Louder, quieter, mute |

## Files

| Keys | Action |
|---|---|
| Enter, Backspace | Open, parent folder |
| Alt+Left, Alt+Right | Back, forward |
| Ctrl+X, Ctrl+C, Ctrl+V | Cut, copy, paste, also between windows |
| F2 | Rename |
| Del, Shift+Del | Move to trash, delete forever |
| Ctrl+Shift+N, Ctrl+N | New folder, new window |
| Ctrl+A, Space | Select everything, select one more |
| Ctrl+F, Ctrl+L | Filter this folder, type a path |
| Ctrl+H, F5 | Hidden files, refresh |
| Alt+Enter | Properties |

Typing letters jumps to the first name that starts with them.

- Files are copied under a temporary name first, so a copy that was interrupted never
  replaces the good old file.
- USB sticks appear in the side bar if `udisks2` is installed. Use the eject button
  before you pull them out.
- The Trash in the side bar shows the files from your home. Files deleted from another
  disk go to a hidden `.Trash-…` folder on that disk.

## Terminal

| Keys | Action |
|---|---|
| Ctrl+Shift+C, Ctrl+Shift+V | Copy, paste |
| Ctrl+Shift+T, Ctrl+Shift+W | New tab, close tab |
| Ctrl+PageUp, Ctrl+PageDown | Change tab |
| Ctrl++, Ctrl+-, Ctrl+0 | Text size |
| Shift+PageUp, Shift+PageDown | Scroll back |

Hold Shift to select text while a program such as `htop` uses the mouse.

## Settings

Changes work at once. Time zone, clock, computer name and the login screen belong to
the whole computer, so they ask for a password. A new screen resolution returns to
the old one after 15 seconds unless you confirm it.

### Wi-Fi

Settings, Network manages Wi-Fi through `iwd`. Set it up once with:

```sh
doas rde-setup --wifi
```

Company networks with a user name (802.1X) need a file in `/var/lib/iwd`; see
`man iwd.network`.

## Starting programs at login

Put or link a `.desktop` file into `~/.config/autostart`. The system-wide folder
`/etc/xdg/autostart` is ignored on purpose, because many packages place services there
that keep memory busy.
