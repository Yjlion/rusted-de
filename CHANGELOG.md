# Changelog

## 0.4.0

- New program: Video player, for films and music, with subtitles, several languages and speed.
  It is the package `rde-video`; **after an update, install it with `apk add rde-video`.**
- **Network** in the panel and the settings, now through NetworkManager: Wi-Fi with hidden
  networks, cables, and fixed addresses. **Installed systems keep their network as it is. To
  change it in Settings, run `doas rde-setup --network` once and restart**; until then
  Settings no longer changes Wi-Fi.
- Bluetooth in the panel and the settings: search, pair, connect. `rde-setup --bluetooth` sets
  it up.
- A right click on the desktop opens a menu.
- New program: Magnifier, a lens around the pointer (Super++, Super+-, Super+0).
- New programs: Logs shows the messages of the system, Services starts and stops services.
- Menu bars in Files, the editor, the video player and Logs. Ctrl+M hides and shows them, also
  in the image viewer and Services; Ctrl+Shift+M in the terminal.
- Settings for a proxy. It can follow `http_proxy` and the other variables of the system.
- Settings, Remote login allows logging in with SSH. It is off at first, on the live CD, too.
- Programs such as browsers can keep the screen on while they show a video.

## 0.3.0

- **The screen now locks and asks for your password** after sleeping, and after it was off.
  Super+L and the button in the menu lock it at once. The lock looks like the login screen,
  on-screen keyboard included.
- **The screen now switches off** when nobody has used the computer for 10 minutes, unless a
  program such as a video player asks it to stay on. Both can be changed in Settings, Power.
- New program: Screenshot. Print takes the whole screen, Shift+Print an area, Alt+Print the
  window in use.
- A warning when the battery is at 10% and at 5%. The brightness keys of laptops work.
- Screens that are connected later get their saved settings.
- Fixed: a mistake in `config.toml` made the desktop forget all settings at the next change.
  Now the file with the mistake is kept as `config.toml.broken`.
- Fixed: the clock was wrong for up to a minute after waking up.
- Fixed: the clock in the panel ignored the first change of the time zone until the next
  login.
- Copying many small files is much faster, and the volume slider no longer sticks.
- The build scripts are prepared for 32-bit PCs and the Raspberry Pi. There are no
  packages for them yet.

## 0.2.0

- New programs: calculator, text editor, image viewer, characters (Super+.), on-screen
  keyboard, and Software for Alpine packages and Flatpak.
- Settings: users can be added, changed and removed; any colour can be the accent.
- Icons, mouse pointers and wallpapers of our own. Folder icons and GTK programs follow the
  accent colour.
- The desktop shows wallpapers itself and no longer needs `swaybg`. **If you never chose a
  picture, you will see the new default wallpaper after this update.** Settings, Appearance,
  "None" returns to the plain colour.
- The login screen has an on-screen keyboard, too.
- A picture while starting and stopping, with `rde-setup --splash`; the live CD has it on.
- The panel can be used by touch. This has not been tried on a real touch screen yet.
- Folders such as Pictures and Downloads are created in your language at the first login.
- Fixed: after a password dialog or a similar moment, the panel could stop changing, its
  clock included, until the next login.

## 0.1.0

First release: session, login screen, panel with notifications, file manager,
terminal, settings, polkit agent, live CD, ten languages.
