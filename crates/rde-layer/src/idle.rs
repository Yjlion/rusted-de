//! Tells when nobody uses the computer, and switches the screens off and on. The compositor
//! does the waiting, so nothing here ever wakes up for it.

use crate::shared;
use crate::state::{Event, Ignore, State};
use smithay_client_toolkit::dispatch2::Dispatch2;
use std::rc::Rc;
use std::time::Duration;
use wayland_client::{Connection, QueueHandle, protocol::wl_output::WlOutput};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    Event as IdleEvent, ExtIdleNotificationV1,
};
use wayland_protocols_wlr::output_power_management::v1::client::zwlr_output_power_v1::Mode;

pub(crate) struct IdleTag;

impl Dispatch2<ExtIdleNotificationV1, State> for IdleTag {
    fn event(
        &self,
        state: &mut State,
        _: &ExtIdleNotificationV1,
        event: IdleEvent,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            IdleEvent::Idled => state.events.push(Event::Idle(true)),
            IdleEvent::Resumed => state.events.push(Event::Idle(false)),
            _ => {}
        }
    }
}

/// Calls back with `true` when nobody has touched the computer for this long, and with
/// `false` once somebody does. Programs that play a video can prevent it. Replaces what was
/// asked for before; zero only stops that.
pub fn on_idle(after: Duration, callback: impl Fn(bool) + 'static) {
    let shared = shared();
    let mut state = shared.state.borrow_mut();
    if let Some(old) = state.idle.take() {
        old.destroy();
    }
    if after.is_zero() {
        return;
    }
    let seat = state.seats.seats().next();
    let (Some(notifier), Some(seat)) = (&state.idle_notifier, seat) else { return };
    let wait = after.as_millis().try_into().unwrap_or(u32::MAX);
    let idle = notifier.get_idle_notification(wait, &seat, &shared.qh, IdleTag);
    state.idle = Some(idle);
    drop(state);
    *shared.idle_callback.borrow_mut() = Some(Rc::new(callback));
}

/// Switches all screens on or off. They stay part of the desktop, so no window moves.
pub fn power_screens(on: bool) {
    let shared = shared();
    let state = shared.state.borrow();
    let Some(manager) = &state.power_manager else { return };
    let outputs: Vec<WlOutput> = state.outputs.outputs().collect();
    for output in outputs {
        let power = manager.get_output_power(&output, &shared.qh, Ignore);
        power.set_mode(if on { Mode::On } else { Mode::Off });
        power.destroy();
    }
}
