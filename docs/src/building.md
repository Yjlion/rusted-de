# Building

The build environment is an Alpine container, so any Linux system with Docker works.

```sh
git clone https://github.com/Yjlion/rusted-de
cd rusted-de
tools/dev cargo build        # makes the container on first use
tools/dev cargo test
tools/dev cargo clippy --all-targets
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

In a running Wayland session you can start a program directly, for example
`tools/dev cargo build -p rde-files` and then `target/musl/debug/rde-files`, if your
system uses musl. On other systems use `cargo run -p rde-files`.

## Packages

```sh
git commit …                  # packages are built from the last commit
tools/dev packaging/build
```

The repository is in `out/repo`, signed with a throwaway key. `packaging/sign KEY`
replaces the signatures with real ones.

## Live CD

```sh
iso/build
iso/run                       # starts it in QEMU
iso/test                      # the automatic check that CI runs, too
iso/screenshots               # takes the pictures in screenshots/
iso/test-install ALPINE-ISO   # follows the installation guide on a fresh Alpine
```

`iso/build` needs Docker (an ordinary container, not a privileged one)
and about 3 GB of free disk space.

## Release

1. Set the version in `Cargo.toml` and add it to `CHANGELOG.md`.
2. Push a tag `vX.Y.Z`. The workflow `iso.yml` builds the ISO, tests it and adds it to
   a release.

`pages.yml` publishes the website and the package repository from `main`. It signs
with the secret `RDE_SIGNING_KEY`.
