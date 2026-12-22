//! Window list through `wlr-foreign-toplevel-management`.

use crate::state::{Event, State};
use smithay_client_toolkit::dispatch2::Dispatch2;
use std::sync::Arc;
use wayland_client::{Connection, QueueHandle, backend::ObjectData};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as handle, ZwlrForeignToplevelHandleV1 as Handle},
    zwlr_foreign_toplevel_manager_v1::{self as manager, ZwlrForeignToplevelManagerV1 as Manager},
};

/// An open application window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Toplevel {
    pub id: u32,
    pub title: String,
    pub app_id: String,
    pub active: bool,
    pub minimized: bool,
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToplevelAction {
    Activate,
    Minimize,
    ToggleMaximize,
    Close,
}

pub(crate) struct ToplevelEntry {
    handle: Handle,
    pending: Toplevel,
    /// The last complete state; `None` until the first `done`.
    pub current: Option<Toplevel>,
}

pub(crate) struct ManagerTag;
pub(crate) struct HandleTag;

impl Dispatch2<Manager, State> for ManagerTag {
    fn event(
        &self,
        state: &mut State,
        _: &Manager,
        event: manager::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            manager::Event::Toplevel { toplevel } => {
                state.next_toplevel += 1;
                state.toplevels.push(ToplevelEntry {
                    handle: toplevel,
                    pending: Toplevel { id: state.next_toplevel, ..Default::default() },
                    current: None,
                });
            }
            manager::Event::Finished => state.toplevel_manager = None,
            _ => {}
        }
    }

    fn event_created_child(_: u16, qh: &QueueHandle<State>) -> Arc<dyn ObjectData> {
        qh.make_data::<Handle, _>(HandleTag)
    }
}

impl Dispatch2<Handle, State> for HandleTag {
    fn event(
        &self,
        state: &mut State,
        proxy: &Handle,
        event: handle::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(index) = state.toplevels.iter().position(|t| &t.handle == proxy) else { return };
        let entry = &mut state.toplevels[index];
        match event {
            handle::Event::Title { title } => entry.pending.title = title,
            handle::Event::AppId { app_id } => entry.pending.app_id = app_id,
            handle::Event::State { state: raw } => {
                let has = |wanted: handle::State| {
                    raw.chunks_exact(4)
                        .any(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]) == wanted as u32)
                };
                entry.pending.active = has(handle::State::Activated);
                entry.pending.minimized = has(handle::State::Minimized);
                entry.pending.maximized = has(handle::State::Maximized);
            }
            handle::Event::Done if entry.current.as_ref() != Some(&entry.pending) => {
                entry.current = Some(entry.pending.clone());
                state.events.push(Event::Toplevels);
            }
            handle::Event::Closed => {
                proxy.destroy();
                state.toplevels.remove(index);
                state.events.push(Event::Toplevels);
            }
            _ => {}
        }
    }
}

impl State {
    pub(crate) fn toplevel_action(&self, id: u32, action: ToplevelAction) {
        let Some(entry) = self.toplevels.iter().find(|t| t.pending.id == id) else { return };
        match action {
            ToplevelAction::Activate => {
                if let Some(seat) = &self.seat {
                    entry.handle.unset_minimized();
                    entry.handle.activate(seat);
                }
            }
            ToplevelAction::Minimize => entry.handle.set_minimized(),
            ToplevelAction::ToggleMaximize if entry.pending.maximized => {
                entry.handle.unset_maximized()
            }
            ToplevelAction::ToggleMaximize => entry.handle.set_maximized(),
            ToplevelAction::Close => entry.handle.close(),
        }
    }
}
