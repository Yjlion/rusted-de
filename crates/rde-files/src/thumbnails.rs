//! Small pictures for the images on screen. The thread only lives while there is
//! something to decode, and only the most recent pictures are kept.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const KEEP: usize = 120;
const PIXELS: u32 = 128;

/// Path and modification time: a changed picture is decoded again.
pub type Key = (PathBuf, i64);
type Pixels = SharedPixelBuffer<Rgba8Pixel>;

#[derive(Default)]
struct Queue {
    waiting: Vec<Key>,
    running: bool,
}

#[derive(Default)]
pub struct Thumbnails {
    /// Most recently used last. `None` could not be decoded.
    kept: RefCell<Vec<(Key, Option<Image>)>>,
    queue: Arc<Mutex<Queue>>,
}

impl Thumbnails {
    pub fn get(&self, key: &Key) -> Option<Image> {
        self.kept.borrow().iter().find(|(k, _)| k == key)?.1.clone()
    }

    pub fn put(&self, key: Key, pixels: Option<Pixels>) {
        let mut kept = self.kept.borrow_mut();
        kept.retain(|(k, _)| *k != key);
        if kept.len() >= KEEP {
            kept.remove(0);
        }
        kept.push((key, pixels.map(Image::from_rgba8)));
    }

    /// Replaces the waiting list by what is visible now.
    pub fn request(&self, visible: Vec<Key>, done: fn(Key, Option<Pixels>)) {
        let mut wanted: Vec<Key> = {
            let mut kept = self.kept.borrow_mut();
            // Moves what is still visible to the safe end.
            kept.sort_by_key(|(k, _)| visible.contains(k));
            visible.into_iter().filter(|key| !kept.iter().any(|(k, _)| k == key)).collect()
        };
        wanted.reverse();
        let mut queue = self.queue.lock().unwrap();
        queue.waiting = wanted;
        if queue.running || queue.waiting.is_empty() {
            return;
        }
        let shared = self.queue.clone();
        let spawned = std::thread::Builder::new().name("thumbnails".into()).spawn(move || {
            loop {
                let key = {
                    let mut queue = shared.lock().unwrap();
                    let Some(key) = queue.waiting.pop() else {
                        queue.running = false;
                        return;
                    };
                    key
                };
                let small = rde_picture::preview(&key.0, PIXELS).ok();
                let pixels = small.map(|small| {
                    Pixels::clone_from_slice(small.as_raw(), small.width(), small.height())
                });
                done(key, pixels);
            }
        });
        queue.running = spawned.is_ok();
    }
}
