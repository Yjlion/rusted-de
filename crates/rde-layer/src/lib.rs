//! Runs Slint components as `wlr-layer-shell` surfaces.
//!
//! The loop sleeps in `poll` until the compositor, another thread or a Slint
//! timer needs it, so an idle panel uses no CPU time.

mod active;
mod background;
mod idle;
mod keys;
mod lock;
mod state;
mod toplevel;
mod typing;
mod window;

pub use active::active_window;
pub use background::{Background, Pixels, background};
pub use idle::{on_idle, power_screens};
pub use lock::{Lock, LockEvent, lock};
pub use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
pub use toplevel::{Toplevel, ToplevelAction};
pub use typing::{Modifiers, VirtualKeyboard, virtual_keyboard};

use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
use slint::platform::{
    EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent,
    duration_until_next_timer_update, update_timers_and_animations,
};
use slint::{ComponentHandle, EventLoopError, LogicalPosition, PlatformError};
use smithay_client_toolkit::{
    compositor::CompositorState,
    output::OutputState,
    registry::RegistryState,
    seat::{SeatState, pointer::PointerEventKind},
    session_lock::{SessionLock, SessionLockState},
    shell::{
        WaylandSurface,
        wlr_layer::{LayerShell, LayerSurface},
    },
    shm::Shm,
};
use state::{Event, Ignore, State, TouchEvent};
use std::cell::RefCell;
use std::error::Error;
use std::os::fd::{AsFd, OwnedFd};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, EventQueue, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_surface::WlSurface},
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use window::LayerWindow;

/// Placement of a layer surface.
#[derive(Clone, Debug)]
pub struct LayerOptions {
    pub namespace: &'static str,
    pub layer: Layer,
    pub anchor: Anchor,
    /// Logical size. Zero stretches between opposite anchors, or uses the
    /// component's preferred size when `fit_content` is set.
    pub size: (u32, u32),
    pub fit_content: bool,
    /// Space reserved at the anchored edge; -1 ignores other panels.
    pub exclusive_zone: i32,
    /// Top, right, bottom, left.
    pub margin: (i32, i32, i32, i32),
    pub keyboard: KeyboardInteractivity,
    /// Name of the screen; without one, or if it is gone, the compositor picks one.
    pub screen: Option<String>,
}

impl Default for LayerOptions {
    fn default() -> Self {
        Self {
            namespace: "rde",
            layer: Layer::Top,
            anchor: Anchor::empty(),
            size: (0, 0),
            fit_content: false,
            exclusive_zone: 0,
            margin: (0, 0, 0, 0),
            keyboard: KeyboardInteractivity::None,
            screen: None,
        }
    }
}

impl LayerOptions {
    fn output(&self, state: &State) -> Option<WlOutput> {
        let name = self.screen.as_ref()?;
        let named = |output: &WlOutput| {
            state.outputs.info(output).is_some_and(|info| info.name.as_ref() == Some(name))
        };
        state.outputs.outputs().find(named)
    }

    /// Without an output the compositor picks one.
    fn create(
        &self,
        state: &State,
        qh: &QueueHandle<State>,
        surface: WlSurface,
        (width, height): (u32, u32),
        output: Option<&WlOutput>,
    ) -> LayerSurface {
        let layer = state.layer_shell.create_layer_surface(
            qh,
            surface,
            self.layer,
            Some(self.namespace),
            output,
        );
        let (top, right, bottom, left) = self.margin;
        layer.set_anchor(self.anchor);
        layer.set_size(width, height);
        layer.set_exclusive_zone(self.exclusive_zone);
        layer.set_margin(top, right, bottom, left);
        layer.set_keyboard_interactivity(self.keyboard);
        layer.commit();
        layer
    }
}

type Tasks = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;
type ToplevelCallback = Rc<dyn Fn(Vec<Toplevel>)>;
type OutputCallback = Rc<dyn Fn(Vec<String>)>;
type IdleCallback = Rc<dyn Fn(bool)>;
type DesktopCallback = Rc<dyn Fn(DesktopPress)>;

/// Where somebody has pressed the background.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopPress {
    /// evdev code of the mouse button; a finger is the left one.
    pub button: u32,
    pub screen: String,
    /// Logical, from the top left of that screen.
    pub position: (f32, f32),
    pub screen_size: (f32, f32),
    pub touch: bool,
}

pub(crate) struct Shared {
    queue: RefCell<EventQueue<State>>,
    qh: QueueHandle<State>,
    state: RefCell<State>,
    windows: RefCell<Vec<Weak<LayerWindow>>>,
    solids: RefCell<Vec<Weak<SolidInner>>>,
    backgrounds: RefCell<Vec<Weak<background::Inner>>>,
    finger: RefCell<Option<Finger>>,
    next_options: RefCell<Option<LayerOptions>>,
    next_lock: RefCell<Option<SessionLock>>,
    lock: RefCell<Option<Rc<lock::Inner>>>,
    toplevel_callback: RefCell<Option<ToplevelCallback>>,
    output_callback: RefCell<Option<OutputCallback>>,
    idle_callback: RefCell<Option<IdleCallback>>,
    desktop_callback: RefCell<Option<DesktopCallback>>,
    key_focus: RefCell<Weak<LayerWindow>>,
    tasks: Tasks,
    wake: Arc<OwnedFd>,
    quit: Arc<Mutex<bool>>,
}

/// The finger that currently plays the mouse.
struct Finger {
    id: i32,
    surface: WlSurface,
    position: (f64, f64),
    /// Where and when it came down.
    start: (f64, f64),
    since: Instant,
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
}

fn shared() -> Rc<Shared> {
    SHARED.with_borrow(|s| s.clone()).expect("rde_layer::init() must be called first")
}

/// Connects to the compositor and installs the Slint platform on this thread.
pub fn init() -> Result<(), Box<dyn Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let mut state = State {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        shm: Shm::bind(&globals, &qh)?,
        layer_shell: LayerShell::bind(&globals, &qh)?,
        locks: SessionLockState::new(&globals, &qh),
        viewporter: globals.bind(&qh, 1..=1, Ignore).ok(),
        virtual_keyboards: globals.bind(&qh, 1..=1, Ignore).ok(),
        single_pixel: globals.bind(&qh, 1..=1, Ignore).ok(),
        idle_notifier: globals.bind(&qh, 1..=1, Ignore).ok(),
        idle: None,
        power_manager: globals.bind(&qh, 1..=1, Ignore).ok(),
        toplevel_manager: state::bind_toplevels(&globals, &qh),
        toplevels: Vec::new(),
        next_toplevel: 0,
        seat: None,
        keyboard: None,
        pointer: None,
        touch: None,
        ctrl: false,
        events: Vec::new(),
    };
    queue.roundtrip(&mut state)?;

    let shared = Rc::new(Shared {
        queue: RefCell::new(queue),
        qh,
        state: RefCell::new(state),
        windows: RefCell::default(),
        solids: RefCell::default(),
        backgrounds: RefCell::default(),
        finger: RefCell::default(),
        next_options: RefCell::default(),
        next_lock: RefCell::default(),
        lock: RefCell::default(),
        toplevel_callback: RefCell::default(),
        output_callback: RefCell::default(),
        idle_callback: RefCell::default(),
        desktop_callback: RefCell::default(),
        key_focus: RefCell::default(),
        tasks: Tasks::default(),
        wake: Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?),
        quit: Arc::default(),
    });
    slint::platform::set_platform(Box::new(LayerPlatform(shared.clone())))?;
    SHARED.set(Some(shared));
    Ok(())
}

/// Creates a component whose window is a layer surface. Use `show()`/`hide()` to map it.
pub fn create<C>(
    options: LayerOptions,
    component: impl FnOnce() -> Result<C, PlatformError>,
) -> Result<C, PlatformError>
where
    C: ComponentHandle,
{
    let shared = shared();
    *shared.next_options.borrow_mut() = Some(options);
    let component = component()?;
    // Slint creates the window lazily; do it now so it takes these options.
    let _ = component.window().size();
    shared.next_options.borrow_mut().take();
    Ok(component)
}

/// Moves a mapped surface relative to its anchor.
pub fn set_margin(window: &slint::Window, top: i32, right: i32, bottom: i32, left: i32) {
    for candidate in shared().live_windows() {
        if std::ptr::eq(candidate.window(), window) {
            candidate.set_margin(top, right, bottom, left);
        }
    }
}

/// Calls back with the list of open windows, now and whenever it changes.
pub fn on_toplevels(callback: impl Fn(Vec<Toplevel>) + 'static) {
    let shared = shared();
    *shared.toplevel_callback.borrow_mut() = Some(Rc::new(callback));
    shared.state.borrow_mut().events.push(Event::Toplevels);
}

/// Names of the screens that are on, such as `VGA-1`.
pub fn outputs() -> Vec<String> {
    let shared = shared();
    let state = shared.state.borrow();
    state.outputs.outputs().filter_map(|o| state.outputs.info(&o)?.name).collect()
}

/// Calls back with these names whenever a screen comes or goes.
pub fn on_outputs(callback: impl Fn(Vec<String>) + 'static) {
    *shared().output_callback.borrow_mut() = Some(Rc::new(callback));
}

/// Calls back when the background is pressed. A finger counts when it is lifted after
/// staying in place for half a second.
pub fn on_desktop_press(callback: impl Fn(DesktopPress) + 'static) {
    *shared().desktop_callback.borrow_mut() = Some(Rc::new(callback));
}

pub fn toplevel_action(id: u32, action: ToplevelAction) {
    shared().state.borrow().toplevel_action(id, action);
}

struct SolidInner {
    layer: LayerSurface,
    buffer: WlBuffer,
    viewport: WpViewport,
    pressed: Rc<dyn Fn(u32)>,
}

impl Drop for SolidInner {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.buffer.destroy();
    }
}

/// A single-colour surface scaled from one pixel by the compositor, so even a
/// full-screen one needs no buffer memory. Disappears when dropped.
pub struct Solid(#[allow(dead_code)] Rc<SolidInner>);

/// `rgba` is not premultiplied. `pressed` receives the evdev button code.
/// Returns `None` if the compositor lacks the needed protocols.
pub fn solid(
    options: LayerOptions,
    [r, g, b, a]: [u8; 4],
    pressed: impl Fn(u32) + 'static,
) -> Option<Solid> {
    let shared = shared();
    let state = shared.state.borrow();
    let channel = |c: u8| (c as u32 * a as u32 / 255) * 0x0101_0101;
    let buffer = state.single_pixel.as_ref()?.create_u32_rgba_buffer(
        channel(r),
        channel(g),
        channel(b),
        a as u32 * 0x0101_0101,
        &shared.qh,
        Ignore,
    );
    let surface = state.compositor.create_surface(&shared.qh);
    let viewport = state.viewporter.as_ref()?.get_viewport(&surface, &shared.qh, Ignore);
    let output = options.output(&state);
    let layer = options.create(&state, &shared.qh, surface, options.size, output.as_ref());
    let inner = Rc::new(SolidInner { layer, buffer, viewport, pressed: Rc::new(pressed) });
    shared.solids.borrow_mut().push(Rc::downgrade(&inner));
    Some(Solid(inner))
}

struct LayerPlatform(Rc<Shared>);

impl Platform for LayerPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let options = self.0.next_options.borrow_mut().take().unwrap_or_default();
        let lock = self.0.next_lock.borrow_mut().take();
        let window = LayerWindow::new(&self.0, options, lock);
        self.0.windows.borrow_mut().push(Rc::downgrade(&window));
        Ok(window)
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        *self.0.quit.lock().unwrap() = false;
        self.0.run().map_err(|e| PlatformError::Other(e.to_string()))
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy {
            tasks: self.0.tasks.clone(),
            wake: self.0.wake.clone(),
            quit: self.0.quit.clone(),
        }))
    }
}

struct Proxy {
    tasks: Tasks,
    wake: Arc<OwnedFd>,
    quit: Arc<Mutex<bool>>,
}

impl Proxy {
    fn wake(&self) -> Result<(), EventLoopError> {
        // Only fails when the counter is saturated, and then the loop wakes anyway.
        let _ = rustix::io::write(&*self.wake, &1u64.to_ne_bytes());
        Ok(())
    }
}

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        *self.quit.lock().unwrap() = true;
        self.wake()
    }
    fn invoke_from_event_loop(
        &self,
        event: Box<dyn FnOnce() + Send>,
    ) -> Result<(), EventLoopError> {
        self.tasks.lock().unwrap().push(event);
        self.wake()
    }
}

impl Shared {
    fn live_windows(&self) -> Vec<Rc<LayerWindow>> {
        let mut windows = self.windows.borrow_mut();
        windows.retain(|w| w.strong_count() > 0);
        windows.iter().filter_map(Weak::upgrade).collect()
    }

    /// Logical height of the smallest screen.
    fn lowest_output(&self) -> Option<u32> {
        let state = self.state.try_borrow().ok()?;
        state
            .outputs
            .outputs()
            .filter_map(|output| state.outputs.info(&output)?.logical_size)
            .map(|(_, height)| height.max(0) as u32)
            .min()
    }

    fn window_of(&self, surface: &WlSurface) -> Option<Rc<LayerWindow>> {
        self.live_windows().into_iter().find(|w| w.owns(surface))
    }

    /// Keys belong to the component of the lock, whichever screen the mouse is on.
    fn window_for_keys(&self, surface: &WlSurface) -> Option<Rc<LayerWindow>> {
        let lock = self.lock.borrow();
        self.window_of(surface)
            .or_else(|| lock.as_ref().filter(|lock| lock.owns(surface))?.window())
    }

    fn solid_of(&self, surface: &WlSurface) -> Option<Rc<SolidInner>> {
        let mut solids = self.solids.borrow_mut();
        solids.retain(|s| s.strong_count() > 0);
        solids.iter().filter_map(Weak::upgrade).find(|s| s.layer.wl_surface() == surface)
    }

    fn live_backgrounds(&self) -> Vec<Rc<background::Inner>> {
        let mut backgrounds = self.backgrounds.borrow_mut();
        backgrounds.retain(|b| b.strong_count() > 0);
        backgrounds.iter().filter_map(Weak::upgrade).collect()
    }

    fn run(&self) -> Result<(), Box<dyn Error>> {
        loop {
            update_timers_and_animations();
            let tasks = std::mem::take(&mut *self.tasks.lock().unwrap());
            tasks.into_iter().for_each(|task| task());

            self.queue.borrow_mut().dispatch_pending(&mut self.state.borrow_mut())?;
            loop {
                let events = std::mem::take(&mut self.state.borrow_mut().events);
                if events.is_empty() {
                    break;
                }
                events.into_iter().for_each(|event| self.deliver(event));
            }

            let windows = self.live_windows();
            windows.iter().for_each(|w| w.draw_if_needed());
            if *self.quit.lock().unwrap() {
                self.queue.borrow().flush()?;
                return Ok(());
            }
            if !self.tasks.lock().unwrap().is_empty() {
                continue;
            }

            let mut timeout = duration_until_next_timer_update();
            if windows.iter().any(|w| w.wants_animation_frame()) {
                let frame = Duration::from_millis(16);
                timeout = Some(timeout.map_or(frame, |t| t.min(frame)));
            }
            drop(windows);
            self.wait(timeout)?;
        }
    }

    fn wait(&self, timeout: Option<Duration>) -> Result<(), Box<dyn Error>> {
        let queue = self.queue.borrow();
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else { return Ok(()) };
        // Round up, or the loop would spin through the last fraction of a millisecond.
        let timeout =
            timeout.map(|t| t + Duration::from_micros(999)).map(|t| rustix::event::Timespec {
                tv_sec: t.as_secs() as _,
                tv_nsec: (t.subsec_millis() * 1_000_000) as _,
            });
        let connection = guard.connection_fd();
        let mut fds = [
            PollFd::new(&connection, PollFlags::IN),
            PollFd::from_borrowed_fd(self.wake.as_fd(), PollFlags::IN),
        ];
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let (readable, woken) = (!fds[0].revents().is_empty(), !fds[1].revents().is_empty());
        if woken {
            let _ = rustix::io::read(&*self.wake, &mut [0u8; 8]);
        }
        if readable {
            match guard.read() {
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock => {}
                result => {
                    result?;
                }
            }
        }
        Ok(())
    }

    fn deliver(&self, event: Event) {
        match event {
            Event::Configure(surface, w, h) => {
                if let Some(solid) = self.solid_of(&surface) {
                    solid.viewport.set_destination(w.max(1) as i32, h.max(1) as i32);
                    surface.attach(Some(&solid.buffer), 0, 0);
                    surface.damage_buffer(0, 0, 1, 1);
                    surface.commit();
                } else if let Some(window) = self.window_of(&surface) {
                    window.configure(w, h);
                } else if self.lock.borrow().as_ref().is_none_or(|l| !l.configure(&surface, w, h)) {
                    let backgrounds = self.live_backgrounds();
                    let _ = backgrounds.iter().any(|b| b.configure(self, &surface, w, h));
                }
            }
            Event::Closed(surface) => {
                if let Some(window) = self.window_of(&surface) {
                    window.closed();
                }
                self.live_backgrounds().iter().for_each(|b| b.closed(&surface));
            }
            Event::Outputs => {
                let lock = self.lock.borrow().clone();
                if let Some(lock) = lock {
                    lock.outputs_changed(self);
                }
                self.live_windows().iter().for_each(|w| w.map());
                self.live_backgrounds().iter().for_each(|b| b.cover(self));
                let callback = self.output_callback.borrow().clone();
                if let Some(callback) = callback {
                    callback(outputs());
                }
            }
            Event::Lock(event) => {
                let lock = self.lock.borrow().clone();
                if let Some(lock) = lock {
                    lock.tell(event);
                }
            }
            Event::Idle(idle) => {
                let callback = self.idle_callback.borrow().clone();
                if let Some(callback) = callback {
                    callback(idle);
                }
            }
            Event::Scale(surface, scale) => {
                if let Some(window) = self.window_of(&surface) {
                    window.set_scale(scale);
                }
            }
            Event::Frame(surface) => {
                if let Some(window) = self.window_of(&surface) {
                    window.frame_done();
                }
            }
            Event::Toplevels => {
                let list = self
                    .state
                    .borrow()
                    .toplevels
                    .iter()
                    .filter_map(|t| t.current.clone())
                    .collect();
                let callback = self.toplevel_callback.borrow().clone();
                if let Some(callback) = callback {
                    callback(list);
                }
            }
            Event::Pointer(event) => self.pointer(event),
            Event::Touch(event) => self.touch(event),
            Event::KeyFocus(surface, focused) => {
                let Some(window) = self.window_for_keys(&surface) else { return };
                if focused {
                    *self.key_focus.borrow_mut() = Rc::downgrade(&window);
                } else {
                    for text in window.pressed_keys.take() {
                        window.dispatch(WindowEvent::KeyReleased { text });
                    }
                    *self.key_focus.borrow_mut() = Weak::new();
                }
                window.dispatch(WindowEvent::WindowActiveChanged(focused));
            }
            Event::Key { sym, utf8, pressed } => {
                let focus = self.key_focus.borrow().upgrade();
                let (Some(window), Some(text)) = (focus, keys::text(sym, utf8)) else { return };
                {
                    let mut down = window.pressed_keys.borrow_mut();
                    down.retain(|t| t != &text);
                    if pressed {
                        down.push(text.clone());
                    }
                }
                window.dispatch(if pressed {
                    WindowEvent::KeyPressed { text }
                } else {
                    WindowEvent::KeyReleased { text }
                });
            }
        }
    }

    /// Slint is told about a mouse. A second finger lifts the first one, so that keys
    /// of a keyboard may overlap when somebody types fast.
    fn touch(&self, event: TouchEvent) {
        let at = |(x, y): (f64, f64)| LogicalPosition::new(x as f32, y as f32);
        let left = PointerEventButton::Left;
        let lift = || {
            let Some(finger) = self.finger.borrow_mut().take() else { return };
            let moved = (finger.position.0 - finger.start.0).abs()
                + (finger.position.1 - finger.start.1).abs();
            if finger.since.elapsed() >= Duration::from_millis(500) && moved < 20.0 {
                self.press_desktop(&finger.surface, finger.position, 0x110, true);
            }
            if let Some(window) = self.window_of(&finger.surface) {
                let position = at(finger.position);
                window.dispatch(WindowEvent::PointerReleased { position, button: left });
                window.dispatch(WindowEvent::PointerExited);
            }
        };
        match event {
            TouchEvent::Down { id, surface, position } => {
                lift();
                if let Some(solid) = self.solid_of(&surface) {
                    let pressed = solid.pressed.clone();
                    drop(solid);
                    pressed(0x110);
                } else {
                    let window = self.window_of(&surface);
                    let since = Instant::now();
                    *self.finger.borrow_mut() =
                        Some(Finger { id, surface, position, start: position, since });
                    let Some(window) = window else { return };
                    let position = at(position);
                    window.dispatch(WindowEvent::PointerMoved { position });
                    window.dispatch(WindowEvent::PointerPressed { position, button: left });
                }
            }
            TouchEvent::Motion { id, position } => {
                let surface = match &mut *self.finger.borrow_mut() {
                    Some(finger) if finger.id == id => {
                        finger.position = position;
                        finger.surface.clone()
                    }
                    _ => return,
                };
                if let Some(window) = self.window_of(&surface) {
                    window.dispatch(WindowEvent::PointerMoved { position: at(position) });
                }
            }
            TouchEvent::Up { id } => {
                if self.finger.borrow().as_ref().is_some_and(|f| f.id == id) {
                    lift();
                }
            }
            TouchEvent::Cancel => {
                // Leaving first, or the release would count as a click.
                let surface = self.finger.borrow_mut().take().map(|f| f.surface);
                if let Some(window) = surface.and_then(|s| self.window_of(&s)) {
                    window.dispatch(WindowEvent::PointerExited);
                }
            }
        }
    }

    fn press_desktop(&self, surface: &WlSurface, (x, y): (f64, f64), button: u32, touch: bool) {
        let place = self.live_backgrounds().iter().find_map(|b| b.place(self, surface));
        let callback = self.desktop_callback.borrow().clone();
        if let (Some((screen, size)), Some(callback)) = (place, callback) {
            let position = (x as f32, y as f32);
            let screen_size = (size.0 as f32, size.1 as f32);
            callback(DesktopPress { button, screen, position, screen_size, touch });
        }
    }

    fn pointer(&self, event: smithay_client_toolkit::seat::pointer::PointerEvent) {
        if let Some(solid) = self.solid_of(&event.surface) {
            if let PointerEventKind::Press { button, .. } = event.kind {
                let pressed = solid.pressed.clone();
                drop(solid);
                pressed(button);
            }
            return;
        }
        let Some(window) = self.window_of(&event.surface) else {
            if let PointerEventKind::Press { button, .. } = event.kind {
                self.press_desktop(&event.surface, event.position, button, false);
            }
            return;
        };
        let position = LogicalPosition::new(event.position.0 as f32, event.position.1 as f32);
        let button = |code| match code {
            0x110 => PointerEventButton::Left,
            0x111 => PointerEventButton::Right,
            0x112 => PointerEventButton::Middle,
            _ => PointerEventButton::Other,
        };
        window.dispatch(match event.kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                WindowEvent::PointerMoved { position }
            }
            PointerEventKind::Leave { .. } => WindowEvent::PointerExited,
            PointerEventKind::Press { button: b, .. } => {
                WindowEvent::PointerPressed { position, button: button(b) }
            }
            PointerEventKind::Release { button: b, .. } => {
                WindowEvent::PointerReleased { position, button: button(b) }
            }
            PointerEventKind::Axis { horizontal, vertical, .. } => WindowEvent::PointerScrolled {
                position,
                delta_x: -horizontal.absolute as f32 * 4.,
                delta_y: -vertical.absolute as f32 * 4.,
            },
        });
    }
}
