//! What every program with a window does the same way. Taken into the crates that need it,
//! like `chooser.rs`.

use rde_common::config::{self, Config};
use slint::{ModelRc, SharedString, VecModel};
use std::path::{Path, PathBuf};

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
