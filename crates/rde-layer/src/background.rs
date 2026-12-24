//! The desktop background: a plain colour, or a picture, on every screen.

use crate::state::{Ignore, State};
use crate::{Anchor, Layer, LayerOptions, Shared, shared};
use rustix::fs::{MemfdFlags, memfd_create};
use smithay_client_toolkit::shell::{WaylandSurface, wlr_layer::LayerSurface};
use std::cell::RefCell;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::rc::Rc;
use std::sync::Arc;
use wayland_client::Proxy;
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_output::WlOutput, wl_shm::Format, wl_surface::WlSurface,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

/// Width, height and `B G R x` bytes.
pub type Pixels = (u32, u32, Vec<u8>);
type Paint = Arc<dyn Fn(u32, u32) -> Option<Pixels> + Send + Sync>;

struct Screen {
    output: WlOutput,
    layer: LayerSurface,
    viewport: WpViewport,
    buffer: WlBuffer,
    /// Logical size.
    size: (u32, u32),
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.buffer.destroy();
    }
}

pub(crate) struct Inner {
    color: [u8; 3],
    paint: Option<Paint>,
    screens: RefCell<Vec<Screen>>,
}

/// Disappears when dropped.
pub struct Background(#[allow(dead_code)] Rc<Inner>);

/// `paint` runs on its own thread and gets the size of a screen in pixels. The colour
/// shows until it is done, and stays if it returns nothing.
pub fn background(
    color: [u8; 3],
    paint: Option<impl Fn(u32, u32) -> Option<Pixels> + Send + Sync + 'static>,
) -> Background {
    let shared = shared();
    let paint = paint.map(|p| Arc::new(p) as Paint);
    let inner = Rc::new(Inner { color, paint, screens: RefCell::default() });
    shared.backgrounds.borrow_mut().push(Rc::downgrade(&inner));
    inner.cover(&shared);
    Background(inner)
}

impl Inner {
    /// One surface for each screen that is there now.
    pub fn cover(&self, shared: &Shared) {
        let state = shared.state.borrow();
        let outputs: Vec<WlOutput> = state.outputs.outputs().collect();
        let mut screens = self.screens.borrow_mut();
        screens.retain(|screen| outputs.contains(&screen.output));
        for output in outputs {
            if !screens.iter().any(|screen| screen.output == output) {
                screens.extend(self.screen(&state, shared, output));
            }
        }
    }

    fn screen(&self, state: &State, shared: &Shared, output: WlOutput) -> Option<Screen> {
        let [r, g, b] = self.color.map(|c| u32::from(c) * 0x0101_0101);
        let single_pixel = state.single_pixel.as_ref()?;
        let viewporter = state.viewporter.as_ref()?;
        let buffer = single_pixel.create_u32_rgba_buffer(r, g, b, u32::MAX, &shared.qh, Ignore);
        let surface = state.compositor.create_surface(&shared.qh);
        let viewport = viewporter.get_viewport(&surface, &shared.qh, Ignore);
        let options = LayerOptions {
            namespace: "rde-background",
            layer: Layer::Background,
            anchor: Anchor::all(),
            exclusive_zone: -1,
            ..Default::default()
        };
        let layer = options.create(state, &shared.qh, surface, (0, 0), Some(&output));
        Some(Screen { output, layer, viewport, buffer, size: (0, 0) })
    }

    /// Name and logical size of the screen that this surface covers.
    pub fn place(&self, shared: &Shared, surface: &WlSurface) -> Option<(String, (u32, u32))> {
        let screens = self.screens.borrow();
        let screen = screens.iter().find(|s| s.layer.wl_surface() == surface)?;
        let name = shared.state.borrow().outputs.info(&screen.output)?.name?;
        Some((name, screen.size))
    }

    pub fn closed(&self, surface: &WlSurface) {
        self.screens.borrow_mut().retain(|s| s.layer.wl_surface() != surface);
    }

    /// Returns whether the surface is one of ours.
    pub fn configure(&self, shared: &Shared, surface: &WlSurface, w: u32, h: u32) -> bool {
        let mut screens = self.screens.borrow_mut();
        let Some(screen) = screens.iter_mut().find(|s| s.layer.wl_surface() == surface) else {
            return false;
        };
        let size = (w.max(1), h.max(1));
        let changed = std::mem::replace(&mut screen.size, size) != size;
        screen.show();
        if let Some(paint) = self.paint.clone().filter(|_| changed) {
            let (width, height) = pixels(&shared.state.borrow(), &screen.output, size);
            let surface = surface.id();
            let spawned = std::thread::Builder::new().name("wallpaper".into()).spawn(move || {
                let Some((width, height, bytes)) = paint(width, height) else { return };
                let Ok(file) = store(&bytes) else { return };
                drop(bytes);
                let _ = slint::invoke_from_event_loop(move || {
                    let shared = crate::shared();
                    for background in shared.live_backgrounds() {
                        let mut screens = background.screens.borrow_mut();
                        // Another size may have been asked for in the meantime.
                        let screen = screens
                            .iter_mut()
                            .find(|s| s.layer.wl_surface().id() == surface && s.size == size);
                        if let Some(screen) = screen {
                            screen.picture(&shared, &file, width, height);
                        }
                    }
                });
            });
            drop(spawned);
        }
        true
    }
}

impl Screen {
    fn show(&self) {
        let surface = self.layer.wl_surface();
        self.viewport.set_destination(self.size.0 as i32, self.size.1 as i32);
        surface.attach(Some(&self.buffer), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
    }

    /// The memory belongs to the compositor from here on; we keep no mapping of it.
    fn picture(&mut self, shared: &Shared, file: &File, width: u32, height: u32) {
        let (w, h) = (width as i32, height as i32);
        let state = shared.state.borrow();
        let pool = state.shm.wl_shm().create_pool(file.as_fd(), w * h * 4, &shared.qh, Ignore);
        let buffer = pool.create_buffer(0, w, h, w * 4, Format::Xrgb8888, &shared.qh, Ignore);
        pool.destroy();
        std::mem::replace(&mut self.buffer, buffer).destroy();
        self.show();
    }
}

fn store(bytes: &[u8]) -> std::io::Result<File> {
    let mut file = File::from(memfd_create("rde-wallpaper", MemfdFlags::CLOEXEC)?);
    file.write_all(bytes)?;
    Ok(file)
}

/// The size of a screen in pixels, turned the way it is looked at.
fn pixels(state: &State, output: &WlOutput, logical: (u32, u32)) -> (u32, u32) {
    let mode = state
        .outputs
        .info(output)
        .and_then(|info| info.modes.iter().find(|mode| mode.current).map(|mode| mode.dimensions));
    let Some((w, h)) = mode.filter(|(w, h)| *w > 0 && *h > 0) else { return logical };
    let (w, h) = (w as u32, h as u32);
    if (w > h) == (logical.0 > logical.1) { (w, h) } else { (h, w) }
}
