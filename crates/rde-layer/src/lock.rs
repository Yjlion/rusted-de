//! Locks the session through `ext-session-lock`. From the moment the compositor agrees,
//! only our surfaces are shown and get input, and that stays so if this program dies.

use crate::state::{Ignore, State};
use crate::{Shared, shared, window::LayerWindow};
use slint::{ComponentHandle, PlatformError};
use smithay_client_toolkit::session_lock::{SessionLock, SessionLockSurface};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::rc::{Rc, Weak};
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_surface::WlSurface};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LockEvent {
    /// Nothing of the session can be seen any more.
    Locked,
    /// The compositor does not want to, because something else has locked it already.
    Refused,
}

/// One colour on a screen that does not show the component.
struct Cover {
    output: WlOutput,
    surface: SessionLockSurface,
    viewport: WpViewport,
    buffer: WlBuffer,
}

impl Drop for Cover {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.buffer.destroy();
    }
}

pub(crate) struct Inner {
    lock: SessionLock,
    color: [u8; 3],
    window: RefCell<Weak<LayerWindow>>,
    covers: RefCell<Vec<Cover>>,
    told: Cell<bool>,
    changed: Box<dyn Fn(LockEvent)>,
}

/// Dropping it does not unlock anything.
pub struct Lock(Rc<Inner>);

/// Asks the compositor to lock the session and shows the component on one screen and
/// `color` on the others.
pub fn lock<C: ComponentHandle>(
    color: [u8; 3],
    changed: impl Fn(LockEvent) + 'static,
    component: impl FnOnce() -> Result<C, PlatformError>,
) -> Result<(C, Lock), Box<dyn Error>> {
    let shared = shared();
    let lock = shared.state.borrow().locks.lock(&shared.qh)?;
    let inner = Rc::new(Inner {
        lock: lock.clone(),
        color,
        window: RefCell::default(),
        covers: RefCell::default(),
        told: Cell::new(false),
        changed: Box::new(changed),
    });
    *shared.lock.borrow_mut() = Some(inner.clone());
    *shared.next_lock.borrow_mut() = Some(lock);
    let component = component()?;
    // Slint creates the window lazily; do it now so that it becomes part of the lock.
    let _ = component.window().size();
    let window = shared.live_windows().into_iter().find(|w| w.locks());
    *inner.window.borrow_mut() = window.as_ref().map(Rc::downgrade).unwrap_or_default();
    component.show()?;
    inner.cover(&shared);
    Ok((component, Lock(inner)))
}

impl Lock {
    /// Shows the session again. Returns once the compositor knows, so that the program may
    /// end right after it.
    pub fn unlock(self) -> Result<(), Box<dyn Error>> {
        self.0.lock.unlock();
        let shared = shared();
        shared.lock.borrow_mut().take();
        let mut queue = shared.queue.borrow_mut();
        queue.roundtrip(&mut shared.state.borrow_mut())?;
        Ok(())
    }
}

impl Inner {
    pub fn tell(&self, event: LockEvent) {
        if !self.told.replace(true) {
            (self.changed)(event);
        }
    }

    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.covers.borrow().iter().any(|c| c.surface.wl_surface() == surface)
    }

    pub fn window(&self) -> Option<Rc<LayerWindow>> {
        self.window.borrow().upgrade()
    }

    /// Screens came or went: the component needs one that is there, the others a cover.
    pub fn outputs_changed(&self, shared: &Shared) {
        let outputs: Vec<WlOutput> = shared.state.borrow().outputs.outputs().collect();
        self.covers.borrow_mut().retain(|cover| outputs.contains(&cover.output));
        if let Some(window) = self.window()
            && window.lock_output().is_none_or(|output| !outputs.contains(&output))
        {
            // A screen may only have one surface.
            if let Some(output) = outputs.first() {
                self.covers.borrow_mut().retain(|cover| cover.output != *output);
            }
            window.closed();
        }
        self.cover(shared);
    }

    fn cover(&self, shared: &Shared) {
        let state = shared.state.borrow();
        let taken = self.window().and_then(|w| w.lock_output());
        let mut covers = self.covers.borrow_mut();
        for output in state.outputs.outputs() {
            if taken.as_ref() == Some(&output) || covers.iter().any(|c| c.output == output) {
                continue;
            }
            // Without these protocols the compositor itself keeps the screen black.
            covers.extend(self.cover_one(&state, shared, output));
        }
    }

    fn cover_one(&self, state: &State, shared: &Shared, output: WlOutput) -> Option<Cover> {
        let [r, g, b] = self.color.map(|c| u32::from(c) * 0x0101_0101);
        let single_pixel = state.single_pixel.as_ref()?;
        let viewporter = state.viewporter.as_ref()?;
        let buffer = single_pixel.create_u32_rgba_buffer(r, g, b, u32::MAX, &shared.qh, Ignore);
        let surface = state.compositor.create_surface(&shared.qh);
        let viewport = viewporter.get_viewport(&surface, &shared.qh, Ignore);
        let surface = self.lock.create_lock_surface(surface, &output, &shared.qh);
        Some(Cover { output, surface, viewport, buffer })
    }

    /// Returns whether the surface is one of the covers.
    pub fn configure(&self, surface: &WlSurface, w: u32, h: u32) -> bool {
        let covers = self.covers.borrow();
        let Some(cover) = covers.iter().find(|c| c.surface.wl_surface() == surface) else {
            return false;
        };
        cover.viewport.set_destination(w.max(1) as i32, h.max(1) as i32);
        surface.attach(Some(&cover.buffer), 0, 0);
        surface.damage_buffer(0, 0, 1, 1);
        surface.commit();
        true
    }
}
