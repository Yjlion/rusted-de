//! Small pictures for the images on screen. The thread only lives while there is
//! something to decode, and only the most recent pictures are kept.

use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const KEEP: usize = 120;
const PIXELS: u32 = 128;
const LARGEST_FILE: u64 = 40 << 20;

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
                let pixels = decode(&key.0);
                done(key, pixels);
            }
        });
        queue.running = spawned.is_ok();
    }
}

fn decode(path: &Path) -> Option<Pixels> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > LARGEST_FILE {
        return None;
    }
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(96 << 20);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let image = DynamicImage::from_decoder(decoder).ok()?;
    let mut small = if image.width() > PIXELS || image.height() > PIXELS {
        image.thumbnail(PIXELS, PIXELS)
    } else {
        image
    };
    if let Some(orientation) = orientation {
        small.apply_orientation(orientation);
    }
    let small = small.into_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(small.as_raw(), small.width(), small.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_down_and_survives_garbage() {
        let dir = crate::test_dir("thumbnails");
        image::RgbImage::new(400, 200).save(dir.join("a.png")).unwrap();
        let pixels = decode(&dir.join("a.png")).unwrap();
        assert_eq!((pixels.width(), pixels.height()), (128, 64));
        std::fs::write(dir.join("b.png"), "not a picture").unwrap();
        assert!(decode(&dir.join("b.png")).is_none());
    }
}
