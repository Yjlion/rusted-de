# Rusted DE

Rusted DE is a small desktop for old computers. It runs on
[Alpine Linux](https://alpinelinux.org), is written in Rust, and draws its windows
with [Slint](https://slint.dev).

One rule decides most questions: **a program uses memory only while you use it.** The
desktop has no background indexer, no update checker, and no service that waits just
in case. What has to run all the time is a short, fixed list, described in
[Architecture](architecture.md).

You get:

- a login screen,
- a panel with menu, open windows, calendar, network, Bluetooth, volume, battery and
  notifications,
- a file manager with trash, previews and removable drives,
- a terminal with tabs,
- a video player, an editor, a calculator, a magnifier and other small programs,
- settings for the look, languages, keyboard, screens, sound, network, services and more,
- ten languages, two of them written from right to left.

It works without a usable graphics card.

New here? Try the [live CD](live-cd.md) or go to [Installing](install.md).
