//! Tells when something changes in the folder on screen.

use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use std::cell::Cell;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub struct Watcher {
    fd: Arc<OwnedFd>,
    watch: Cell<Option<i32>>,
}

impl Watcher {
    pub fn new(changed: impl Fn() + Send + 'static) -> io::Result<Self> {
        let fd = Arc::new(inotify::init(CreateFlags::CLOEXEC)?);
        let own = fd.clone();
        std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
            let mut buffer = [MaybeUninit::uninit(); 4096];
            let mut reader = inotify::Reader::new(&*own, &mut buffer);
            let mut dirty = false;
            while let Ok(event) = reader.next() {
                // This one only confirms that we stopped watching a folder.
                dirty |= !event.events().contains(ReadFlags::IGNORED);
                if dirty && reader.is_buffer_empty() {
                    dirty = false;
                    // Collects bursts, such as a program writing many files.
                    std::thread::sleep(Duration::from_millis(250));
                    changed();
                }
            }
        })?;
        Ok(Self { fd, watch: Cell::new(None) })
    }

    pub fn follow(&self, dir: &Path) {
        if let Some(old) = self.watch.take() {
            let _ = inotify::remove_watch(&*self.fd, old);
        }
        let flags = WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::ONLYDIR;
        // Some file systems cannot be watched; F5 still works there.
        self.watch.set(inotify::add_watch(&*self.fd, dir, flags).ok());
    }
}
