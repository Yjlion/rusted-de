# Contributing

Bug reports, translations and patches are welcome at
<https://github.com/Yjlion/rusted-de>. For a bug, please add the model of the
computer, `free -m`, and `~/.local/state/rusted-de/session.log`.

Before sending a patch, run what CI runs:

```sh
tools/dev cargo fmt --check
tools/dev cargo clippy --workspace --all-targets -- -D warnings
tools/dev cargo test --workspace
tools/dev cargo build --workspace && tools/dev tools/smoke
tools/translations.py --check
```

`iso/test` starts the live CD in a virtual machine and tries the whole desktop, including the
lock, sleeping and logging in. Please run it after changes there.

## Rules of the house

- **No new background process and no timer that runs while idle.** Wait for an event
  instead. `strace -f -c -p PID` shows whether a program really sleeps.
- **Measure memory.** `grep ^Pss /proc/PID/smaps_rollup` before and after.
- **Every dependency has to earn its place.** Prefer a few lines of code to a crate
  that brings thirty others.
- **All visible text goes through `@tr()`** in a `.slint` file. Rust code passes enums,
  not sentences. Run `tools/translations.py` after adding text.
- **Check the mirrored layout** with `language = "he"`.
- **`rde-admin` only grows with a good reason**, with tests for what it must refuse.

The license is GPL-3.0-only. By contributing you agree that your work is published
under it.
