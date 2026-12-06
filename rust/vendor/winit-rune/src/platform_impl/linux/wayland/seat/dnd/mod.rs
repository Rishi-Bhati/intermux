//! InterMux: Wayland drop target.
//!
//! Files dragged onto a window from another app arrive as on X11: `HoveredFile` for each file
//! once the drag's `text/uri-list` (or the one URL a KDE Plasma task manager button carries) has
//! been read, `DroppedFile` for each on the drop, and `HoveredFileCancelled` when the drag leaves
//! without dropping. The list is read from the drag offer through a non-blocking pipe on the
//! event loop, so nothing waits on the source app. Only the `Copy` action is accepted.
//!
//! The drag's position goes out as `CursorMoved` (and `CursorLeft` when it leaves), as the
//! pointer's would: a window has no other way to learn where a Wayland drag is. Each move is
//! followed by the files again (`HoveredFile`, at most once per loop turn), so a consumer that
//! aims a file drag at the pointer when files are hovered aims it again at the new position, and
//! the drop sends the files once more at the drop point before `DroppedFile`.

pub mod uri;

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::PathBuf;

use sctk::data_device_manager::data_device::{DataDeviceData, DataDeviceHandler};
use sctk::data_device_manager::data_offer::{DataOfferData, DataOfferHandler, DragOffer};
use sctk::data_device_manager::DataDeviceManagerState;
use sctk::globals::GlobalData;
use sctk::reexports::calloop::generic::Generic;
use sctk::reexports::calloop::{Interest, Mode, PostAction, RegistrationToken};
use sctk::reexports::client::protocol::wl_data_device::WlDataDevice;
use sctk::reexports::client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use sctk::reexports::client::protocol::wl_data_offer::WlDataOffer;
use sctk::reexports::client::protocol::wl_surface::WlSurface;
use sctk::reexports::client::{delegate_dispatch, Connection, Proxy, QueueHandle};

use crate::dpi::{LogicalPosition, PhysicalPosition};
use crate::event::{Event, WindowEvent};
use crate::platform_impl::wayland::state::WinitState;
use crate::platform_impl::wayland::{self, DeviceId, WindowId};

/// The types taken, first one first: what file managers, desktops and app menus put file drags
/// in, then the one URL (`file:` or `applications:`) a KDE Plasma task manager button carries,
/// which offers no `text/uri-list`.
const TYPES: [&str; 2] = ["text/uri-list", "text/x-orgkdeplasmataskmanager_taskurl"];

/// A larger list is not a file drag a person made.
const MAX_LIST: usize = 1 << 20;

/// The file drag over one of the windows.
pub struct Drag {
    device: WlDataDevice,
    offer: DragOffer,
    window_id: WindowId,
    /// The drag's place on the window's surface, in logical pixels.
    at: (f64, f64),
    /// The files once the list has been read; empty when the drag carries none.
    paths: Option<Vec<PathBuf>>,
    /// The pipe the list is being read from.
    read: Option<RegistrationToken>,
    /// The action the compositor chose (`wl_data_offer.action`).
    action: DndAction,
    hovered: bool,
    dropped: bool,
}

impl WinitState {
    /// Ends the drag in progress, telling the window if it had seen the files.
    fn dnd_cancel(&mut self) {
        let Some(drag) = self.dnd.take() else { return };
        if let Some(token) = drag.read {
            self.loop_handle.remove(token);
        }
        if drag.dropped {
            drag.offer.destroy();
        }
        if drag.hovered {
            self.events_sink
                .push_window_event(WindowEvent::HoveredFileCancelled, drag.window_id);
        }
        self.events_sink.push_window_event(
            WindowEvent::CursorLeft {
                device_id: device_id(),
            },
            drag.window_id,
        );
        self.dispatched_events = true;
    }

    /// The drag's position to the window, as the pointer's.
    fn dnd_position(&mut self) {
        let Some(drag) = &self.dnd else { return };
        let Some(window) = self.windows.get_mut().get(&drag.window_id) else {
            return;
        };
        let scale_factor = window.lock().unwrap().scale_factor();
        let position: PhysicalPosition<f64> =
            LogicalPosition::new(drag.at.0, drag.at.1).to_physical(scale_factor);
        self.events_sink.push_window_event(
            WindowEvent::CursorMoved {
                device_id: device_id(),
                position,
            },
            drag.window_id,
        );
        self.dispatched_events = true;
    }

    /// The files to the window again, unless they're still waiting in this loop turn's events.
    fn dnd_hover(&mut self) {
        let Some(drag) = &mut self.dnd else { return };
        let Some(paths) = drag.paths.as_ref().filter(|paths| !paths.is_empty()) else {
            return;
        };
        let window_id = crate::window::WindowId(drag.window_id);
        let waiting = self.events_sink.window_events.iter().any(|event| {
            matches!(
                event,
                Event::WindowEvent { window_id: id, event: WindowEvent::HoveredFile(_) }
                    if *id == window_id
            )
        });
        drag.hovered = true;
        if waiting {
            return;
        }
        for path in paths {
            self.events_sink
                .push_window_event(WindowEvent::HoveredFile(path.clone()), drag.window_id);
        }
        self.dispatched_events = true;
    }

    /// The drop, once both it and the list have arrived.
    fn dnd_deliver(&mut self) {
        let Some(drag) = &self.dnd else { return };
        if !drag.dropped || drag.paths.is_none() {
            return;
        }
        let paths = drag.paths.clone().unwrap_or_default();
        if paths.is_empty() {
            self.dnd_cancel();
            return;
        }
        // The files at the drop point first, so the drop lands where it was made.
        self.dnd_position();
        self.dnd_hover();
        let Some(drag) = self.dnd.take() else { return };
        for path in paths {
            self.events_sink
                .push_window_event(WindowEvent::DroppedFile(path), drag.window_id);
        }
        // `finish` is a protocol error after no action was chosen.
        if !drag.action.is_empty() {
            drag.offer.finish();
        }
        drag.offer.destroy();
        self.dispatched_events = true;
    }

    /// What the pipe gave, when it closed.
    fn dnd_read_done(&mut self, data: &[u8]) {
        let Some(drag) = &mut self.dnd else { return };
        drag.read = None;
        let paths = uri::parse_uri_list(data);
        if paths.is_empty() && !drag.dropped {
            // Nothing to drop here: the pointer says so for the rest of the drag.
            drag.offer.accept_mime_type(drag.offer.serial, None);
            drag.offer.set_actions(DndAction::empty(), DndAction::empty());
        }
        drag.paths = Some(paths);
        if drag.dropped {
            self.dnd_deliver();
        } else {
            self.dnd_position();
            self.dnd_hover();
        }
    }

    /// Starts reading the drag's list, on the event loop.
    fn dnd_read(&mut self, offer: &DragOffer, mime: &str) -> Option<RegistrationToken> {
        let file = File::from(OwnedFd::from(offer.receive(mime.to_owned()).ok()?));
        // SAFETY: `fd` is the pipe's read end, owned by `file`; only its status flags change.
        unsafe {
            let fd = file.as_raw_fd();
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                return None;
            }
        }
        let mut data = Vec::new();
        let source = Generic::new(file, Interest::READ, Mode::Level);
        self.loop_handle
            .insert_source(source, move |_, file, state: &mut WinitState| {
                let mut buf = [0u8; 4096];
                loop {
                    match (&**file).read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) if data.len() + n <= MAX_LIST => data.extend_from_slice(&buf[..n]),
                        Ok(_) => {
                            data.clear();
                            break;
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => {}
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            return Ok(PostAction::Continue)
                        }
                        Err(_) => {
                            data.clear();
                            break;
                        }
                    }
                }
                state.dnd_read_done(&std::mem::take(&mut data));
                Ok(PostAction::Remove)
            })
            .ok()
    }

    fn dnd_is(&self, device: &WlDataDevice) -> bool {
        self.dnd.as_ref().is_some_and(|drag| drag.device == *device)
    }
}

impl DataDeviceHandler for WinitState {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
        surface: &WlSurface,
    ) {
        self.dnd_cancel();
        let Some(offer) = device
            .data::<DataDeviceData>()
            .and_then(DataDeviceData::drag_offer)
        else {
            return;
        };
        // Only a window's own surface takes files, not its decorations.
        let window_id = wayland::make_wid(surface);
        let mime = offer.with_mime_types(|types| {
            TYPES
                .into_iter()
                .find(|mime| types.iter().any(|t| t == mime))
        });
        let read = mime
            .filter(|_| self.windows.get_mut().contains_key(&window_id))
            .and_then(|mime| Some((mime, self.dnd_read(&offer, mime)?)));
        let Some((mime, read)) = read else {
            offer.accept_mime_type(offer.serial, None);
            offer.set_actions(DndAction::empty(), DndAction::empty());
            return;
        };
        offer.accept_mime_type(offer.serial, Some(mime.to_owned()));
        // Only `Copy`: a `Move` would let the source delete the files once the drop finishes.
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        self.dnd = Some(Drag {
            device: device.clone(),
            offer,
            window_id,
            at: (x, y),
            paths: None,
            read: Some(read),
            action: DndAction::empty(),
            hovered: false,
            dropped: false,
        });
        self.dnd_position();
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        // A drop is followed by a leave; the drop finishes on its own.
        if self.dnd_is(device) && !self.dnd.as_ref().is_some_and(|drag| drag.dropped) {
            self.dnd_cancel();
        }
    }

    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
    ) {
        if !self.dnd_is(device) {
            return;
        }
        let Some(drag) = &mut self.dnd else { return };
        if drag.at == (x, y) {
            return;
        }
        drag.at = (x, y);
        let hovered = drag.hovered;
        self.dnd_position();
        if hovered {
            self.dnd_hover();
        }
    }

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        if !self.dnd_is(device) {
            return;
        }
        if let Some(drag) = &mut self.dnd {
            drag.dropped = true;
        }
        self.dnd_deliver();
    }
}

impl DataOfferHandler for WinitState {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        offer: &mut DragOffer,
        action: DndAction,
    ) {
        if let Some(drag) = self.dnd.as_mut().filter(|drag| drag.offer == *offer) {
            drag.action = action;
        }
    }
}

fn device_id() -> crate::event::DeviceId {
    crate::event::DeviceId(crate::platform_impl::DeviceId::Wayland(DeviceId))
}

// Drags only: InterMux never offers data, so `wl_data_source` isn't dispatched.
delegate_dispatch!(WinitState: [WlDataDeviceManager: GlobalData] => DataDeviceManagerState);
delegate_dispatch!(WinitState: [WlDataDevice: DataDeviceData] => DataDeviceManagerState);
delegate_dispatch!(WinitState: [WlDataOffer: DataOfferData] => DataDeviceManagerState);
