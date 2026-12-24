# Using the desktop

## The panel

From one end to the other: the menu, your favourite programs, open windows, and then
Bluetooth, network, volume, keyboard layout (with more than one), notifications, battery and
clock. In
Hebrew and Yiddish everything is mirrored.

- **Menu**: type to search, Enter starts the first result. The buttons for locking, sleeping,
  restarting and switching off are here.
- **Clock**: opens a calendar.
- **Network**: shows the networks around you and connects to them. Needs
  [NetworkManager](#network).
- **Bluetooth**: connects and disconnects your devices. The button is only there if the
  computer has Bluetooth.
- **Volume**: click for the slider, or turn the mouse wheel over the icon.
- **Keyboard**: opens and closes the on-screen keyboard. Switch this button on in
  Settings, Panel.
- **Bell**: past notifications and the "Do not disturb" switch.

Which programs and buttons sit on the panel is set in Settings, Panel.

## The desktop

A right click on the background, or a long press on a touch screen, opens a menu: files,
terminal, another wallpaper, screens, the magnifier, settings and the lock.

## Menu bars

Files, the editor, the video player and Logs start with a menu bar; the terminal, the image
viewer and Services have one that is hidden at first. Ctrl+M shows and hides it, in the
terminal Ctrl+Shift+M. Settings, Appearance has a switch for each. F10 opens the first menu.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Super | Menu |
| Super+Enter | Terminal |
| Super+E | Files |
| Super+I | Settings |
| Super+. | Characters |
| Super+L | Lock the screen |
| Super++, Super+- | Magnifier on and larger, smaller |
| Super+0 | Magnifier on or off |
| Print | Picture of the whole screen |
| Shift+Print | Picture of an area |
| Alt+Print, Super+Print | Picture of the window in use |
| Super+Space | Next keyboard layout |
| Alt+Tab | Next window |
| Alt+F4 | Close the window |
| Super+Arrow | Window to one half of the screen |
| Volume keys | Louder, quieter, mute |
| Brightness keys | Brighter, darker, on laptops |

## Lock, sleep and battery

The screen switches off when nobody has used the computer for 10 minutes. After that, and
after sleeping, it asks for your password. Laptops sleep when the lid is closed. Settings,
Power changes the time and whether the password is asked for. Programs that show a video
can keep the screen on.

The lock looks like the login screen. Super+Space or the button at the bottom changes the
keyboard layout, and the on-screen keyboard is there, too. Programs keep running behind it.
On further screens there is only the background. If you cannot get in, see
[Problems and answers](troubleshooting.md).

At 10% and at 5% of the battery there is a warning. The computer does not switch itself off.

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

A right click opens a menu with these and more. Hold Shift to select text while a program such as `htop` uses the mouse.

## Calculator

Type a whole calculation such as `3*(4+5)^2` and press Enter. `%` after a number means a
part of what stands before it: `80+25%` is 100. A click on an older result uses it again.

## Text editor

| Keys | Action |
|---|---|
| Ctrl+N, Ctrl+O | New window, open |
| Ctrl+S, Ctrl+Shift+S | Save, save as |
| Ctrl+Z, Ctrl+Shift+Z | Undo, redo |
| Ctrl+F, Ctrl+H | Find, find and replace |
| Ctrl++, Ctrl+-, Ctrl+0 | Text size |

It is made for notes and settings: text in UTF-8, up to 200 KB. Old
computers already get slow with files of 100 KB; for those, use an editor in the terminal. If another program changes the file meanwhile, the editor says so. Hebrew and Arabic lines read correctly, but start at the
left edge.

## Image viewer

| Keys | Action |
|---|---|
| Left, Right | Previous, next picture in the folder |
| +, -, 0 | Larger, smaller, fit into the window |
| R | Rotate the view; the file stays as it is |
| F11 | Full screen |

It shows PNG, JPEG, GIF (without movement), WebP, BMP and SVG.

## Video player

Plays films and music. It is a package of its own, `rde-video`, because the decoders need
about 90 MB; the live CD has it.

| Keys | Action |
|---|---|
| Space | Pause, go on |
| Left, Right | Ten seconds back, forward |
| Up, Down, M | Louder, quieter, sound off |
| PageUp, PageDown | Previous, next file in the folder |
| +, -, 0 | Faster, slower, normal speed |
| F or F11, or a double click | Full screen |
| Ctrl+O | Open |

- Other languages and subtitles inside of a film are in the menus Sound and Subtitles.
  Subtitles in a file of their own appear by themselves if it has the same name:
  `film.mp4` and `film.srt`.
- Songs of a folder follow each other. Films do so only if you open several at once.
- It knows MP4, MKV, WebM, AVI, MOV, FLV, Windows Media and the usual sound files. For MPEG
  recordings (`.mpg`, `.ts`) and AV1, `apk add gst-plugins-bad` (65 MB); the player says
  when it needs that.
- The processor does all the work. If a film is too much for it, pictures are left out and
  the sound goes on. Films in 480p are kinder to old computers than those in 720p.

## Magnifier

A lens around the pointer, for reading small things. The bar at the top changes how much it
magnifies and how large it is. The shortcuts work without the bar.

## Logs

Shows the messages of the system, of the kernel and of the desktop, and other logs in
`/var/log`, with filters for text, program and importance. New messages appear by
themselves. Only members of `wheel` may read the log of the system.

## Services

Shows the programs that work in the background, such as the one for the network. A click on
one shows what it is for, and lets you stop, start and restart it, or change whether it
starts together with the computer. This needs the password of an administrator. What the
desktop cannot do without is locked.

## Screenshot

Takes a picture of the whole screen, of the window in use or of an area, at once or after 3,
5 or 10 seconds, with or without the mouse pointer. To choose an area, draw a box on the
picture; this also works by touch. Then:

| Keys | Action |
|---|---|
| Ctrl+S, Ctrl+Shift+S | Save in Pictures, save as |
| Ctrl+C | Copy |
| Ctrl+N | New picture |
| Esc | Do not keep it |

## Characters

A click types the character into the window you used before, a right click copies it. The
names to search for are English. Coloured emoji are missing.

## On-screen keyboard

For touch screens and broken keyboards. It has the layouts chosen in Settings. Shift,
AltGr, Ctrl and Alt hold for the next key; pressed twice they stay. Starting the program
again closes it. The login screen has the same keyboard, behind the button in its bottom
bar. There, accent keys that wait for the next letter type the accent itself.

Touch input has not been tried on a real touch screen yet.

## Software

Finds, installs, updates and removes programs from two places:

- **Alpine packages** are small and belong to the whole computer. Before a change you see
  what else comes along or goes. What the system or the desktop needs cannot be removed
  here.
- **Flatpak programs** from Flathub are larger and bring their own libraries. Software
  asks before it adds Flathub. "Only for me" needs no password and lands in your home
  folder; "for all users" belongs to the whole computer.

Alpine's own rule for Flatpak lets members of the group `wheel` install and remove
Flatpak programs for all users **without a password**. Others are asked for the password
of an administrator; the libraries of a program they remove stay until an administrator
removes one. A polkit rule for the actions `org.freedesktop.Flatpak.*` changes that.

On the live CD, everything installed is gone after a restart, and it needs memory.

## Settings

Changes work at once. Time zone, clock, computer name and the login screen belong to
the whole computer, so they ask for a password. A new screen resolution returns to
the old one after 15 seconds unless you confirm it.

### Users

An administrator is a member of the group `wheel`. One always has to remain, and nobody
can remove their own account or somebody who is logged in. If you keep the files of a
removed user, they stay in `/home` and only `root` can open them, so that the next new user
does not get them by accident.

### Colours of other programs

The accent colour, dark mode, icons and pointer also apply to programs made with GTK 3
and 4 after their next start. Programs with a style of their own ignore them.

### Network

The panel and Settings, Network change connections through NetworkManager: Wi-Fi with hidden
networks, cables, and fixed addresses. The live CD has it. On an installed system, set it up
once and restart:

```sh
doas rde-setup --network
```

This also replaces what `setup-alpine` has set up. Known Wi-Fi networks of `iwd` stay. If
`/etc/network/interfaces` contains fixed addresses, the command stops and changes nothing.
`rde-setup --undo` brings the old network back, together with the text login.

Company networks with a user name (802.1X) need a file in `/var/lib/iwd`; see
`man iwd.network`. For a VPN use `nmcli`.

### Proxy

Some networks reach the internet only through a proxy. There are three choices:

- **As the system says** uses the variables `http_proxy`, `https_proxy`, `all_proxy` and
  `no_proxy` if the computer sets them at login, and shows them. This is the default.
- **No proxy** removes them.
- **The following** uses the addresses you enter.

Programs started afterwards get these variables. Programs that ask for the settings of GNOME
get them, too. "Also for installing software" is for all users of the computer. It does not
accept addresses with a password, because everybody could read them there.

### Bluetooth

Finds devices, pairs them and removes them. Keyboards, mice and headphones connect by
themselves afterwards. The live CD has it. On an installed system:

```sh
doas rde-setup --bluetooth
```

### Remote login

With SSH you can use the computer from another one. It is **off** until you switch it on, and
stays on after a restart. Settings shows what to type on the other computer, and the
fingerprint it should show there. `root` and accounts without a password cannot log in.

On an installed system, `apk add openssh` first. See also [Live CD](live-cd.md#from-another-computer).

## Starting programs at login

Put or link a `.desktop` file into `~/.config/autostart`. The system-wide folder
`/etc/xdg/autostart` is ignored on purpose, because many packages place services there
that keep memory busy.
