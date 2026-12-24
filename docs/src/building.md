# Building

The build environment is an Alpine container, so any Linux system with Docker works.

```sh
git clone https://github.com/Yjlion/rusted-de
cd rusted-de
tools/dev cargo build        # makes the container on first use
tools/dev cargo test --workspace
tools/dev cargo clippy --workspace --all-targets
```

`tools/dev` runs a command inside the container as your own user. The results are in
`target/musl`.

## Seeing the programs

A compositor without a screen can take screenshots:

```sh
tools/dev tools/headless 'rde-files & sleep 2; grim out/files.png'
```

`wtype` types and `wlrctl pointer` moves the mouse there. `RDE_SIZE=1024x600` sets the
size of the screen.

`tools/imitation/run 'SCRIPT'` does the same with an imitated NetworkManager and BlueZ, for work
on the network and Bluetooth without the hardware.

In a running Wayland session you can start a program directly, for example
`tools/dev cargo build -p rde-files` and then `target/musl/debug/rde-files`, if your
system uses musl. On other systems use `cargo run -p rde-files`.

## Packages

```sh
git commit …                  # packages are built from the last commit
tools/dev packaging/build
```

The repository is in `out/repo/x86_64`, signed with a throwaway key. `packaging/sign KEY`
replaces the signatures with real ones.

## Live CD

```sh
iso/build
iso/run                       # starts it in QEMU
iso/test                      # the automatic check that CI runs, too
iso/screenshots               # takes the pictures in screenshots/
iso/test-install ALPINE-ISO   # follows the installation guide on a fresh Alpine
```

`iso/test` also needs QEMU. `iso/build` needs Docker (an ordinary container, not a privileged one)
and about 3 GB of free disk space.

## Other computers

Releases are for 64-bit PCs (x86_64). The files are prepared for others, but switched
off with `#`:

| `RDE_ARCH` | For | How it is built |
|---|---|---|
| `x86` | 32-bit PCs | Directly on every PC |
| `aarch64` | Raspberry Pi 3, 4, 5 and Zero 2 | On a computer with ARM, or emulated |
| `armv7` | Raspberry Pi 2 | Emulated |
| `armhf` | Raspberry Pi 1 and Zero | Emulated |

**`x86`** was built once, for version 0.3.0, and passed `iso/test` in a virtual machine on a
modern processor. Only the test of installing packages failed, because `pages.yml` does not
publish 32-bit packages yet. It has not run on a real old computer. **The three for ARM have
never been built.**

To switch one on:

1. `packaging/APKBUILD`: use the other `arch=` line, with only what you need.
2. Build:

   ```sh
   git commit …
   RDE_ARCH=x86 tools/dev packaging/build
   RDE_ARCH=x86 iso/build                 # PCs only
   iso/test --iso out/iso/rusted-de-…-x86.iso
   ```

   Emulating ARM on a PC needs `qemu-user-static` with `binfmt` and takes hours.
3. For the releases: remove the `#` in `packages.yml`, `iso.yml` and `pages.yml`, all in
   `.github/workflows`.

### Raspberry Pi

There is no ISO, because a Raspberry Pi starts from an SD card without GRUB. Write
[Alpine's own image](https://alpinelinux.org/downloads/) for the Raspberry Pi to the card,
install Alpine with `setup-alpine`, then follow [Installing](install.md) with a repository
that contains the packages for its processor. `iso/rpi` holds a list of packages and the
boot files for an image of our own later. **None of this has run on a Raspberry Pi.**

## Release

1. Set the version in `Cargo.toml` and add it to `CHANGELOG.md`.
2. Push a tag `vX.Y.Z`. The workflow `iso.yml` builds the ISO, tests it and adds it to
   a release.

The same workflow runs without a release after every push to `main`. `audit.yml` looks
once a week for known security holes in the crates we use.

`pages.yml` publishes the website and the package repository from `main`. It signs
with the secret `RDE_SIGNING_KEY`.
