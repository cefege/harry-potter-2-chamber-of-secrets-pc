//! A guest queue on winit's connection preserves both relative-pointer deltas.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::{collections::HashMap, sync::Arc};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    protocol::{wl_pointer, wl_registry, wl_seat},
};
use wayland_protocols::wp::relative_pointer::zv1::client::{
    zwp_relative_pointer_manager_v1 as manager, zwp_relative_pointer_v1 as relative,
};
use winit::window::Window;

struct Seat {
    seat: wl_seat::WlSeat,
    pointer: Option<wl_pointer::WlPointer>,
    relative: Option<relative::ZwpRelativePointerV1>,
    focused: bool,
}

struct State {
    surface: usize,
    manager: Option<manager::ZwpRelativePointerManagerV1>,
    manager_name: Option<u32>,
    seats: HashMap<u32, Seat>,
    raw: (f64, f64),
    accelerated: (f64, f64),
}

impl State {
    fn attach(&mut self, name: u32, qh: &QueueHandle<Self>) {
        let Some(manager) = &self.manager else { return };
        let Some(seat) = self.seats.get_mut(&name) else { return };
        if seat.relative.is_none()
            && let Some(pointer) = &seat.pointer
        {
            seat.relative = Some(manager.get_relative_pointer(pointer, qh, name));
        }
    }
    fn remove_seat(&mut self, name: u32) {
        if let Some(seat) = self.seats.remove(&name) {
            if let Some(relative) = seat.relative {
                relative.destroy();
            }
            if let Some(pointer) = seat.pointer
                && pointer.version() >= 3
            {
                pointer.release();
            }
            if seat.seat.version() >= 5 {
                seat.seat.release();
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_seat" => {
                let seat = registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(5), qh, name);
                state.seats.insert(name, Seat { seat, pointer: None, relative: None, focused: false });
            }
            wl_registry::Event::Global { name, interface, .. }
                if interface == "zwp_relative_pointer_manager_v1" && state.manager.is_none() =>
            {
                state.manager =
                    Some(registry.bind::<manager::ZwpRelativePointerManagerV1, _, _>(name, 1, qh, ()));
                state.manager_name = Some(name);
                let names: Vec<_> = state.seats.keys().copied().collect();
                for name in names {
                    state.attach(name, qh);
                }
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.remove_seat(name);
                if state.manager_name == Some(name) {
                    state.manager = None;
                    state.manager_name = None;
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_seat::WlSeat, u32> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        name: &u32,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(capabilities) } = event {
            if let Some(entry) = state.seats.get_mut(name) {
                if capabilities.contains(wl_seat::Capability::Pointer) && entry.pointer.is_none() {
                    entry.pointer = Some(seat.get_pointer(qh, *name));
                } else if !capabilities.contains(wl_seat::Capability::Pointer) {
                    if let Some(relative) = entry.relative.take() {
                        relative.destroy();
                    }
                    if let Some(pointer) = entry.pointer.take()
                        && pointer.version() >= 3
                    {
                        pointer.release();
                    }
                    entry.focused = false;
                }
            }
            state.attach(*name, qh);
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(seat) = state.seats.get_mut(name) {
            match event {
                wl_pointer::Event::Enter { surface, .. } => {
                    seat.focused = surface.id().as_ptr() as usize == state.surface
                }
                wl_pointer::Event::Leave { .. } => seat.focused = false,
                _ => {}
            }
        }
    }
}
impl Dispatch<manager::ZwpRelativePointerManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &manager::ZwpRelativePointerManagerV1,
        _: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<relative::ZwpRelativePointerV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &relative::ZwpRelativePointerV1,
        event: relative::Event,
        name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if !state.seats.get(name).is_some_and(|seat| seat.focused) {
            return;
        }
        if let relative::Event::RelativeMotion { dx, dy, dx_unaccel, dy_unaccel, .. } = event {
            state.raw.0 += dx_unaccel;
            state.raw.1 += dy_unaccel;
            state.accelerated.0 += dx;
            state.accelerated.1 += dy;
        }
    }
}

pub(super) struct Mouse {
    queue: EventQueue<State>,
    state: State,
    _registry: wl_registry::WlRegistry,
    // The display and surface outlive the guest backend and its proxies.
    _window: Arc<Window>,
}
impl Mouse {
    pub(super) fn new(window: Arc<Window>) -> Result<Self, String> {
        let display = match window.display_handle().map_err(|e| e.to_string())?.as_raw() {
            RawDisplayHandle::Wayland(handle) => handle.display,
            _ => return Err("not a Wayland display".into()),
        };
        let surface = match window.window_handle().map_err(|e| e.to_string())?.as_raw() {
            RawWindowHandle::Wayland(handle) => handle.surface.as_ptr() as usize,
            _ => return Err("not a Wayland surface".into()),
        };
        // The retained winit window keeps the foreign display alive until after the queue is dropped.
        let backend =
            unsafe { wayland_backend::client::Backend::from_foreign_display(display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let queue = connection.new_event_queue();
        let state = State {
            surface,
            manager: None,
            manager_name: None,
            seats: HashMap::new(),
            raw: (0.0, 0.0),
            accelerated: (0.0, 0.0),
        };
        let registry = connection.display().get_registry(&queue.handle(), ());
        let mut mouse = Self { queue, state, _registry: registry, _window: window };
        mouse.queue.roundtrip(&mut mouse.state).map_err(|e| e.to_string())?;
        if mouse.state.manager.is_none() {
            return Err("Wayland compositor does not support relative pointer input".into());
        }
        mouse.queue.roundtrip(&mut mouse.state).map_err(|e| e.to_string())?;
        mouse.queue.roundtrip(&mut mouse.state).map_err(|e| e.to_string())?;
        Ok(mouse)
    }
    pub(super) fn sample(&mut self) -> Result<crate::mouse_state::RelativeSample, String> {
        self.queue.dispatch_pending(&mut self.state).map_err(|e| e.to_string())?;
        if self.state.manager.is_none() {
            return Err("Wayland relative pointer manager was removed".into());
        }
        self.queue.flush().map_err(|e| e.to_string())?;
        Ok((std::mem::take(&mut self.state.raw), std::mem::take(&mut self.state.accelerated)))
    }
}
impl Drop for Mouse {
    fn drop(&mut self) {
        let names: Vec<_> = self.state.seats.keys().copied().collect();
        for name in names {
            self.state.remove_seat(name);
        }
        if let Some(manager) = self.state.manager.take() {
            manager.destroy();
        }
        let _ = self.queue.flush();
    }
}
