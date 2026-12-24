//! A Slint window drawn into a layer surface with the software renderer.

use crate::{LayerOptions, Shared, state::State};
use slint::platform::software_renderer::{
    PremultipliedRgbaColor, RepaintBufferType, SoftwareRenderer, TargetPixel,
};
use slint::platform::{Renderer, WindowAdapter, WindowEvent, WindowProperties};
use slint::{LogicalSize, PhysicalSize, PlatformError, SharedString, Window};
use smithay_client_toolkit::{
    compositor::FrameCallbackData,
    session_lock::{SessionLock, SessionLockSurface},
    shell::{WaylandSurface, wlr_layer::LayerSurface},
    shm::slot::{Buffer, SlotPool},
};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use wayland_client::protocol::{wl_output::WlOutput, wl_shm, wl_surface};

/// `wl_shm` ARGB8888, premultiplied, little endian.
#[repr(transparent)]
#[derive(Clone, Copy, Default)]
struct Argb(u32);

impl TargetPixel for Argb {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let inverse = 255 - c.alpha as u32;
        let mix = |shift: u32, new: u8| {
            let old = (self.0 >> shift) & 0xff;
            (((old * inverse + 127) / 255) + new as u32).min(255) << shift
        };
        self.0 = mix(24, c.alpha) | mix(16, c.red) | mix(8, c.green) | mix(0, c.blue);
    }
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self(0xff00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }
    fn background() -> Self {
        Self(0)
    }
}

struct Buffers {
    pool: SlotPool,
    buffers: [Buffer; 2],
    size: PhysicalSize,
    /// Frames drawn since these buffers were created.
    frames: u64,
}

/// What the compositor takes the surface for.
enum Role {
    Layer(LayerSurface),
    Lock(SessionLockSurface, WlOutput),
}

impl Role {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Self::Layer(layer) => layer.wl_surface(),
            Self::Lock(surface, _) => surface.wl_surface(),
        }
    }
}

struct Mapped {
    role: Role,
    buffers: Option<Buffers>,
    configured: bool,
    waiting_for_frame: bool,
}

pub(crate) struct LayerWindow {
    window: Window,
    renderer: SoftwareRenderer,
    shared: Weak<Shared>,
    options: RefCell<LayerOptions>,
    /// Part of a locked session instead of a layer.
    lock: Option<SessionLock>,
    mapped: RefCell<Option<Mapped>>,
    /// Logical size and integer scale.
    size: Cell<(u32, u32)>,
    scale: Cell<i32>,
    redraw: Cell<bool>,
    visible: Cell<bool>,
    preferred: Cell<(u32, u32)>,
    pub pressed_keys: RefCell<Vec<SharedString>>,
}

impl LayerWindow {
    pub fn new(shared: &Rc<Shared>, options: LayerOptions, lock: Option<SessionLock>) -> Rc<Self> {
        Rc::new_cyclic(|weak: &Weak<Self>| Self {
            window: Window::new(weak.clone()),
            renderer: SoftwareRenderer::new(),
            shared: Rc::downgrade(shared),
            size: Cell::new(options.size),
            options: RefCell::new(options),
            lock,
            mapped: RefCell::default(),
            scale: Cell::new(1),
            redraw: Cell::new(false),
            visible: Cell::new(false),
            preferred: Cell::new((1, 1)),
            pressed_keys: RefCell::default(),
        })
    }

    pub fn owns(&self, surface: &wl_surface::WlSurface) -> bool {
        self.mapped.borrow().as_ref().is_some_and(|m| m.role.wl_surface() == surface)
    }

    pub fn locks(&self) -> bool {
        self.lock.is_some()
    }

    /// The screen that shows this part of the lock.
    pub fn lock_output(&self) -> Option<WlOutput> {
        match &self.mapped.borrow().as_ref()?.role {
            Role::Lock(_, output) => Some(output.clone()),
            Role::Layer(_) => None,
        }
    }

    /// Slint reports geometry errors for a disappearing component; there is nobody to tell.
    pub fn dispatch(&self, event: WindowEvent) {
        let _ = self.window.dispatch_event_with_result(event);
    }

    fn requested_size(&self) -> (u32, u32) {
        let options = self.options.borrow();
        if options.fit_content {
            let (w, mut h) = self.preferred.get();
            if let Some(limit) = self.shared.upgrade().and_then(|s| s.lowest_output()) {
                h = h.min(limit.saturating_sub(64)).max(1);
            }
            (
                if options.size.0 > 0 { options.size.0 } else { w },
                if options.size.1 > 0 { options.size.1 } else { h },
            )
        } else {
            options.size
        }
    }

    /// Creates the layer surface. Does nothing without an output; `Outputs` retries.
    pub fn map(&self) {
        let Some(shared) = self.shared.upgrade() else { return };
        if !self.visible.get() || self.mapped.borrow().is_some() {
            return;
        }
        let state = shared.state.borrow();
        let Some(output) = state.outputs.outputs().next() else { return };
        let surface = state.compositor.create_surface(&shared.qh);
        let role = match &self.lock {
            Some(lock) => {
                Role::Lock(lock.create_lock_surface(surface, &output, &shared.qh), output)
            }
            None => {
                let (options, size) = (self.options.borrow(), self.requested_size());
                let output = options.output(&state);
                Role::Layer(options.create(&state, &shared.qh, surface, size, output.as_ref()))
            }
        };
        *self.mapped.borrow_mut() =
            Some(Mapped { role, buffers: None, configured: false, waiting_for_frame: false });
    }

    pub fn closed(&self) {
        *self.mapped.borrow_mut() = None;
        self.map();
    }

    pub fn set_margin(&self, top: i32, right: i32, bottom: i32, left: i32) {
        self.options.borrow_mut().margin = (top, right, bottom, left);
        if let Some(Mapped { role: Role::Layer(layer), .. }) = &*self.mapped.borrow() {
            layer.set_margin(top, right, bottom, left);
            layer.commit();
        }
    }

    pub fn configure(&self, width: u32, height: u32) {
        let wanted = self.requested_size();
        let size = (
            if width > 0 { width } else { wanted.0.max(1) },
            if height > 0 { height } else { wanted.1.max(1) },
        );
        if let Some(mapped) = &mut *self.mapped.borrow_mut() {
            mapped.configured = true;
        }
        self.size.set(size);
        self.dispatch(WindowEvent::ScaleFactorChanged { scale_factor: self.scale.get() as f32 });
        self.dispatch(WindowEvent::Resized {
            size: LogicalSize::new(size.0 as f32, size.1 as f32),
        });
        self.redraw.set(true);
    }

    pub fn set_scale(&self, scale: i32) {
        if self.scale.replace(scale) != scale {
            if let Some(mapped) = &*self.mapped.borrow() {
                mapped.role.wl_surface().set_buffer_scale(scale);
            }
            let (w, h) = self.size.get();
            self.configure(w, h);
        }
    }

    pub fn frame_done(&self) {
        if let Some(mapped) = &mut *self.mapped.borrow_mut() {
            mapped.waiting_for_frame = false;
        }
    }

    pub fn wants_animation_frame(&self) -> bool {
        self.window.has_active_animations()
            && self.mapped.borrow().as_ref().is_some_and(|m| m.configured && !m.waiting_for_frame)
    }

    pub fn draw_if_needed(&self) {
        let Some(shared) = self.shared.upgrade() else { return };
        if !self.redraw.get() && !self.window.has_active_animations() {
            return;
        }
        // Rendering evaluates Slint bindings, which must not find `mapped` borrowed.
        let Some(mut mapped) = self.mapped.borrow_mut().take() else { return };
        if mapped.configured && !mapped.waiting_for_frame && self.draw(&shared, &mut mapped) {
            self.redraw.set(self.window.has_active_animations());
        }
        if self.visible.get() {
            *self.mapped.borrow_mut() = Some(mapped);
        }
    }

    /// Returns whether a frame was submitted.
    fn draw(&self, shared: &Shared, mapped: &mut Mapped) -> bool {
        let size = self.size();
        if mapped.buffers.as_ref().is_none_or(|b| b.size != size) {
            mapped.buffers = Buffers::new(&shared.state.borrow(), size);
        }
        let Some(buffers) = &mut mapped.buffers else { return false };
        let buffer = &buffers.buffers[(buffers.frames % 2) as usize];
        // Still being read by the compositor: its release event wakes us to try again.
        let Some(canvas) = buffer.canvas(&mut buffers.pool) else { return false };

        self.renderer.set_repaint_buffer_type(if buffers.frames == 0 {
            RepaintBufferType::NewBuffer
        } else {
            RepaintBufferType::SwappedBuffers
        });
        // SAFETY: `Argb` is a transparent `u32`, for which every bit pattern is valid.
        let (prefix, pixels, _) = unsafe { canvas.align_to_mut::<Argb>() };
        assert!(prefix.is_empty(), "shm buffers are page aligned");
        let region = self.renderer.render(pixels, size.width as usize);

        let surface = mapped.role.wl_surface();
        let mut damaged = false;
        for (origin, extent) in region.iter() {
            damaged = true;
            surface.damage_buffer(origin.x, origin.y, extent.width as i32, extent.height as i32);
        }
        // Without a change the compositor keeps the other buffer, maybe for ever, so the next
        // frame must not wait for it. Both have the same content then.
        if damaged && buffer.attach_to(surface).is_ok() {
            buffers.frames += 1;
            surface.frame(&shared.qh, FrameCallbackData(surface.clone()));
            surface.commit();
            mapped.waiting_for_frame = true;
        }
        true
    }
}

impl Buffers {
    fn new(state: &State, size: PhysicalSize) -> Option<Self> {
        let (w, h) = (size.width as i32, size.height as i32);
        let mut pool = SlotPool::new((w * h * 8) as usize, &state.shm).ok()?;
        let mut create = || Some(pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888).ok()?.0);
        let buffers = [create()?, create()?];
        Some(Self { pool, buffers, size, frames: 0 })
    }
}

impl WindowAdapter for LayerWindow {
    fn window(&self) -> &Window {
        &self.window
    }

    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }

    fn size(&self) -> PhysicalSize {
        let (w, h) = self.size.get();
        let scale = self.scale.get() as u32;
        PhysicalSize::new(w * scale, h * scale)
    }

    fn request_redraw(&self) {
        self.redraw.set(true);
    }

    fn set_visible(&self, visible: bool) -> Result<(), PlatformError> {
        self.visible.set(visible);
        if visible {
            self.map();
        } else {
            *self.mapped.borrow_mut() = None;
        }
        Ok(())
    }

    fn update_window_properties(&self, properties: WindowProperties<'_>) {
        if !self.options.borrow().fit_content {
            return;
        }
        let preferred = properties.layout_constraints().preferred;
        let size = (preferred.width.ceil().max(1.) as u32, preferred.height.ceil().max(1.) as u32);
        if self.preferred.replace(size) != size
            && let Some(Mapped { role: Role::Layer(layer), .. }) = &*self.mapped.borrow()
        {
            let (w, h) = self.requested_size();
            layer.set_size(w, h);
            layer.commit();
        }
    }
}
