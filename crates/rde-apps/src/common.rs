//! What every program here does the same way.

use rde_common::config::{self, Config};
use rustix::fs::{FlockOperation, flock, inotify};
use rustix::process::{Pid, Signal, kill_process};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

pub fn strings<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> ModelRc<SharedString> {
    model(items.into_iter().map(|s| SharedString::from(s.as_ref())))
}

pub fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

/// Calls back on the thread of the window when the settings change.
pub fn on_settings(changed: fn(Config)) {
    let dir = Config::path().parent().map(Path::to_path_buf).unwrap_or_default();
    config::watch(dir, "config.toml", move || {
        let _ = slint::invoke_from_event_loop(move || changed(Config::load()));
    });
}

/// Tells about changes in folders, from a sleeping thread.
pub struct Watcher(Arc<OwnedFd>);

impl Watcher {
    pub fn new(changed: impl Fn() + Send + 'static) -> io::Result<Self> {
        let fd = Arc::new(inotify::init(inotify::CreateFlags::CLOEXEC)?);
        let own = fd.clone();
        std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
            let mut buffer = [std::mem::MaybeUninit::uninit(); 4096];
            let mut reader = inotify::Reader::new(&*own, &mut buffer);
            while reader.next().is_ok() {
                if reader.is_buffer_empty() {
                    // Collects bursts, such as a program that writes line after line.
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    changed();
                }
            }
        })?;
        Ok(Self(fd))
    }

    /// Folders that cannot be watched are left out.
    pub fn add(&self, folder: &Path) {
        let flags = inotify::WatchFlags::MODIFY
            | inotify::WatchFlags::CREATE
            | inotify::WatchFlags::DELETE
            | inotify::WatchFlags::MOVED_TO
            | inotify::WatchFlags::ONLYDIR;
        let _ = inotify::add_watch(&*self.0, folder, flags);
    }
}

/// Keeps a change that the person made in the program itself.
pub fn save_settings(change: impl FnOnce(&mut Config)) {
    if let Err(error) = Config::update(change) {
        rde_common::log!("cannot save the configuration: {error}");
    }
}

/// Closes a window as its frame would, once the menu that asks for it is gone.
pub fn close(window: &(impl slint::ComponentHandle + 'static)) {
    let window = window.as_weak();
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(window) = window.upgrade() {
            window.window().dispatch_event(slint::platform::WindowEvent::CloseRequested);
        }
    });
}

/// A file argument, which may also be a `file://` address.
pub fn path_argument(argument: &std::ffi::OsStr) -> PathBuf {
    let path = match argument.to_str().and_then(|text| text.strip_prefix("file://")) {
        Some(address) => PathBuf::from(decode(address)),
        None => PathBuf::from(argument),
    };
    std::path::absolute(&path).unwrap_or(path)
}

fn decode(address: &str) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    let bytes = address.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let digit = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
        if bytes[i] == b'%'
            && let (Some(high), Some(low)) = (digit(i + 1), digit(i + 2))
        {
            out.push((high * 16 + low) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    std::ffi::OsString::from_vec(out)
}

/// Puts something on the clipboard; without a type it is text. `wl-copy` stays behind to
/// answer programs that paste, so ours may end.
pub fn copy(kind: Option<&str>, bytes: &[u8]) -> io::Result<()> {
    let mut command = Command::new("wl-copy");
    if let Some(kind) = kind {
        command.args(["--type", kind]);
    }
    let mut child = command.stdin(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes)?;
    }
    match child.wait()?.success() {
        true => Ok(()),
        false => Err(io::Error::other("wl-copy failed")),
    }
}

/// Inserts text at the cursor of the focused field, as if it had been typed. The field
/// can undo it, which it cannot when its text is replaced.
pub fn type_into<C: ComponentHandle + 'static>(window: &slint::Weak<C>, text: SharedString) {
    let window = window.clone();
    // Later, because Slint may still be busy with the click that led here.
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(window) = window.upgrade() {
            window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.window().dispatch_event(WindowEvent::KeyReleased { text });
        }
    });
}

/// For small windows that are there once: starting the program again closes it.
pub fn only_one(name: &str) -> Result<Option<File>, Box<dyn std::error::Error>> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let path = dir.ok_or("XDG_RUNTIME_DIR is not set")?.join(format!("{name}.pid"));
    let mut file =
        File::options().create(true).truncate(false).read(true).write(true).open(path)?;
    if flock(&file, FlockOperation::NonBlockingLockExclusive).is_ok() {
        file.set_len(0)?;
        file.rewind()?;
        write!(file, "{}", std::process::id())?;
        return Ok(Some(file));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    if let Some(pid) = text.trim().parse().ok().and_then(Pid::from_raw)
        // The number may be an old one that somebody else has now.
        && fs::read_to_string(format!("/proc/{}/cmdline", pid.as_raw_nonzero()))
            .is_ok_and(|line| line.contains("rde-"))
    {
        kill_process(pid, Signal::TERM)?;
    }
    Ok(None)
}

/// `apply_theme!` with the theme of this crate.
#[macro_export]
macro_rules! themed {
    ($window:expr, $config:expr) => {
        rde_common::apply_theme!($window, $crate::Theme, $config)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(path_argument("file:///a%20b/%C3%BC%".as_ref()), Path::new("/a b/ü%"));
        assert_eq!(path_argument("/a%20b".as_ref()), Path::new("/a%20b"));
        assert!(path_argument("x".as_ref()).is_absolute());
    }
}
