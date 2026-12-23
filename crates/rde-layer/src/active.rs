//! Finds the window in use, by the name under which `ext-foreign-toplevel-list` knows it.
//! Works without `init`, also in programs with ordinary windows.

use std::error::Error;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::{self, WlRegistry},
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as named, ExtForeignToplevelHandleV1 as Named},
    ext_foreign_toplevel_list_v1::{self as names, ExtForeignToplevelListV1 as Names},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as handle, ZwlrForeignToplevelHandleV1 as Handle},
    zwlr_foreign_toplevel_manager_v1::{self as manager, ZwlrForeignToplevelManagerV1 as Manager},
};

struct Window<H> {
    handle: Option<H>,
    title: String,
    app_id: String,
    active: bool,
    identifier: String,
}

impl<H> Window<H> {
    fn same<T>(&self, other: &Window<T>) -> bool {
        self.title == other.title && self.app_id == other.app_id
    }
}

/// One protocol knows which window is active, the other its identifier.
#[derive(Default)]
struct Finder {
    windows: Vec<Window<Handle>>,
    named: Vec<Window<Named>>,
}

/// `None` if no window is active, or the compositor lacks one of the protocols.
pub fn active_window() -> Result<Option<String>, Box<dyn Error>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Finder>(&connection)?;
    let qh = queue.handle();
    let manager: Result<Manager, _> = globals.bind(&qh, 1..=3, ());
    let names: Result<Names, _> = globals.bind(&qh, 1..=1, ());
    if manager.is_err() || names.is_err() {
        return Ok(None);
    }
    let mut finder = Finder::default();
    // The first answer brings the windows, the second what they are called.
    queue.roundtrip(&mut finder)?;
    queue.roundtrip(&mut finder)?;
    Ok(identifier(&finder.windows, &finder.named))
}

/// Windows that look the same are in the same order in both lists.
fn identifier<A, B>(windows: &[Window<A>], named: &[Window<B>]) -> Option<String> {
    let active = windows.iter().position(|w| w.active)?;
    let before = windows[..active].iter().filter(|w| w.same(&windows[active])).count();
    let found = named.iter().filter(|w| w.same(&windows[active])).nth(before)?;
    Some(found.identifier.clone())
}

impl Dispatch<WlRegistry, GlobalListContents> for Finder {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<Manager, ()> for Finder {
    fn event(
        finder: &mut Self,
        _: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let manager::Event::Toplevel { toplevel } = event {
            finder.windows.push(new(toplevel));
        }
    }
    event_created_child!(Finder, Manager, [manager::EVT_TOPLEVEL_OPCODE => (Handle, ())]);
}

impl Dispatch<Names, ()> for Finder {
    fn event(
        finder: &mut Self,
        _: &Names,
        event: names::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let names::Event::Toplevel { toplevel } = event {
            finder.named.push(new(toplevel));
        }
    }
    event_created_child!(Finder, Names, [names::EVT_TOPLEVEL_OPCODE => (Named, ())]);
}

fn new<H>(handle: H) -> Window<H> {
    Window {
        handle: Some(handle),
        title: String::new(),
        app_id: String::new(),
        active: false,
        identifier: String::new(),
    }
}

fn of<'a, H: Proxy + PartialEq>(
    windows: &'a mut [Window<H>],
    handle: &H,
) -> Option<&'a mut Window<H>> {
    windows.iter_mut().find(|w| w.handle.as_ref() == Some(handle))
}

impl Dispatch<Handle, ()> for Finder {
    fn event(
        finder: &mut Self,
        proxy: &Handle,
        event: handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(window) = of(&mut finder.windows, proxy) else { return };
        match event {
            handle::Event::Title { title } => window.title = title,
            handle::Event::AppId { app_id } => window.app_id = app_id,
            handle::Event::State { state } => {
                let activated = (handle::State::Activated as u32).to_ne_bytes();
                window.active = state.as_chunks().0.contains(&activated);
            }
            _ => {}
        }
    }
}

impl Dispatch<Named, ()> for Finder {
    fn event(
        finder: &mut Self,
        proxy: &Named,
        event: named::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(window) = of(&mut finder.named, proxy) else { return };
        match event {
            named::Event::Title { title } => window.title = title,
            named::Event::AppId { app_id } => window.app_id = app_id,
            named::Event::Identifier { identifier } => window.identifier = identifier,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_right_one_of_several() {
        let window = |title: &str, active, identifier: &str| Window::<()> {
            handle: None,
            title: title.into(),
            app_id: "app".into(),
            active,
            identifier: identifier.into(),
        };
        let windows = [window("a", false, ""), window("b", false, ""), window("a", true, "")];
        let named = [window("a", false, "1"), window("b", false, "2"), window("a", false, "3")];
        assert_eq!(identifier(&windows, &named), Some("3".into()));
        assert_eq!(identifier(&windows[..2], &named), None);
        assert_eq!(identifier(&windows, &named[..2]), None);
    }
}
