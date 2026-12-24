# Live CD

The live CD starts the desktop without touching the hard disk. Download the ISO from
the [releases page](https://github.com/Yjlion/rusted-de/releases) and check it:

```sh
sha256sum -c rusted-de-*.iso.sha256
```

## Writing it to a USB stick

This **erases the stick**. Find its name with `lsblk`; it looks like `/dev/sdX`,
without a number at the end.

```sh
dd if=rusted-de-0.4.0-x86_64.iso of=/dev/sdX bs=4M conv=fsync
```

The same file can be burned to a DVD. It starts on computers with BIOS and with UEFI.
**Secure Boot has to be off.**

## Starting

| Menu entry | Use it when |
|---|---|
| Rusted DE | Normally. Programs are read from the disc when they are needed |
| Rusted DE, copied to memory | You have 1 GB of memory or more. Faster, and the disc can be removed |
| Rusted DE, simple graphics | The screen stays black or garbled. Also shows no picture while starting |

The desktop opens by itself. The user is `live` with the password `live`, which is
also what password dialogs ask for. Everything you change is gone after switching off.
The live CD does not lock the screen by itself; Settings, Power changes that.

## From another computer

Logging in with SSH is off. Settings, Remote login allows it, but only with a new password,
because everybody knows `live`.

If the computer has no usable screen, press `e` in the boot menu and add `rde.ssh` to the end
of the line that starts with `linux`. SSH is then on from the start, with a random password.
It appears on the text console (Ctrl+Alt+F1), together with the address.

## Installing to the hard disk

The live CD has no graphical installer. Alpine's own installer asks a few questions
in the terminal. It can **erase the disk you choose**, so save your files first.

1. Connect to the internet, by cable or in Settings, Network.
2. Open a terminal and run `doas setup-alpine`. Choose `sys` when it asks how to use
   the disk.
3. Restart without the CD, log in as root and follow [Installing](install.md).
