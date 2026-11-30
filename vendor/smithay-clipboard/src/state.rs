use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::mem;
use std::os::unix::io::{AsRawFd, RawFd};
use std::rc::Rc;

use sctk::data_device_manager::data_device::{DataDevice, DataDeviceHandler};
use sctk::data_device_manager::data_offer::{DataOfferError, DataOfferHandler, DragOffer};
use sctk::data_device_manager::data_source::{CopyPasteSource, DataSourceHandler};
use sctk::data_device_manager::{DataDeviceManagerState, WritePipe};
use sctk::primary_selection::PrimarySelectionManagerState;
use sctk::primary_selection::device::{PrimarySelectionDevice, PrimarySelectionDeviceHandler};
use sctk::primary_selection::selection::{PrimarySelectionSource, PrimarySelectionSourceHandler};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::pointer::{PointerData, PointerEvent, PointerEventKind, PointerHandler};
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::{
    delegate_data_device, delegate_pointer, delegate_primary_selection, delegate_registry,
    delegate_seat, registry_handlers,
};

use sctk::reexports::calloop::{LoopHandle, PostAction, RegistrationToken};
use sctk::reexports::client::globals::GlobalList;
use sctk::reexports::client::protocol::wl_data_device::WlDataDevice;
use sctk::reexports::client::protocol::wl_data_device_manager::DndAction;
use sctk::reexports::client::protocol::wl_data_source::WlDataSource;
use sctk::reexports::client::protocol::wl_keyboard::WlKeyboard;
use sctk::reexports::client::protocol::wl_pointer::WlPointer;
use sctk::reexports::client::protocol::wl_seat::WlSeat;
use sctk::reexports::client::protocol::wl_surface::WlSurface;
use sctk::reexports::client::{Connection, Dispatch, Proxy, QueueHandle};
use sctk::reexports::protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
    zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
};
use wayland_backend::client::ObjectId;

use crate::file_drag::FileDrags;
use crate::mime::{ALLOWED_MIME_TYPES, MimeType, normalize_to_lf};
use crate::worker::SelectionReply;

pub struct State {
    primary_selection_manager_state: Option<PrimarySelectionManagerState>,
    data_device_manager_state: Option<DataDeviceManagerState>,
    pub exit: bool,

    registry_state: RegistryState,
    seat_state: SeatState,

    seats: HashMap<ObjectId, ClipboardSeatState>,
    next_selection_read: u64,
    /// The latest seat which got an event.
    latest_seat: Option<ObjectId>,

    loop_handle: LoopHandle<'static, Self>,
    queue_handle: QueueHandle<Self>,
    file_drags: FileDrags,

    primary_sources: Vec<(PrimarySelectionSource, Rc<[u8]>)>,
    data_sources: Vec<(CopyPasteSource, Rc<[u8]>)>,
}

impl State {
    #[must_use]
    pub fn new(
        globals: &GlobalList,
        queue_handle: &QueueHandle<Self>,
        loop_handle: LoopHandle<'static, Self>,
    ) -> Option<Self> {
        // NOTE: while it's mutable, it's not part of the hash compute.
        #[allow(clippy::mutable_key_type)]
        let seats = HashMap::new();

        let data_device_manager_state = DataDeviceManagerState::bind(globals, queue_handle).ok();
        let primary_selection_manager_state =
            PrimarySelectionManagerState::bind(globals, queue_handle).ok();

        // When both globals are not available nothing could be done.
        if data_device_manager_state.is_none() && primary_selection_manager_state.is_none() {
            return None;
        }

        let seat_state = SeatState::new(globals, queue_handle);
        let mut state = Self {
            registry_state: RegistryState::new(globals),
            queue_handle: queue_handle.clone(),
            file_drags: FileDrags::new(loop_handle.clone()),
            primary_selection_manager_state,
            primary_sources: Vec::new(),
            data_device_manager_state,
            data_sources: Vec::new(),
            latest_seat: None,
            loop_handle,
            exit: false,
            seat_state,
            seats,
            next_selection_read: 0,
        };
        for seat in state.seat_state.seats() {
            state.add_seat(&seat);
        }
        Some(state)
    }

    /// Store selection for the given target.
    ///
    /// Selection source is only created when `Some(())` is returned.
    pub fn store_selection(&mut self, ty: SelectionTarget, contents: String) -> Option<()> {
        let latest = self.latest_seat.as_ref()?;
        let seat = self.seats.get_mut(latest)?;

        if !seat.has_focus {
            return None;
        }

        let contents = Rc::from(contents.into_bytes());

        match ty {
            SelectionTarget::Clipboard => {
                let mgr = self.data_device_manager_state.as_ref()?;
                let device = seat.data_device.as_ref()?;
                let source =
                    mgr.create_copy_paste_source(&self.queue_handle, ALLOWED_MIME_TYPES.iter());
                source.set_selection(device, seat.latest_serial);
                self.data_sources.push((source, contents));
            }
            SelectionTarget::Primary => {
                let mgr = self.primary_selection_manager_state.as_ref()?;
                let device = seat.primary_device.as_ref()?;
                let source =
                    mgr.create_selection_source(&self.queue_handle, ALLOWED_MIME_TYPES.iter());
                source.set_selection(device, seat.latest_serial);
                self.primary_sources.push((source, contents));
            }
        }

        Some(())
    }

    /// Load selection for the given target.
    pub fn load_selection(&mut self, ty: SelectionTarget, reply: &SelectionReply) -> Result<()> {
        let supported = match ty {
            SelectionTarget::Clipboard => self.data_device_manager_state.is_some(),
            SelectionTarget::Primary => self.primary_selection_manager_state.is_some(),
        };
        if !supported {
            return Err(Error::other("requested selection is not supported"));
        }

        let latest = self
            .latest_seat
            .clone()
            .ok_or_else(|| Error::other("no events received on any seat"))?;
        let seat = self
            .seats
            .get_mut(&latest)
            .ok_or_else(|| Error::other("active seat lost"))?;

        if !seat.has_focus {
            return Err(Error::other("client doesn't have focus"));
        }

        let (read_pipe, mime_type) = match ty {
            SelectionTarget::Clipboard => {
                let selection = seat
                    .data_device
                    .as_ref()
                    .and_then(|data| data.data().selection_offer())
                    .ok_or_else(|| Error::other("selection is empty"))?;

                let mime_type = selection
                    .with_mime_types(MimeType::find_allowed)
                    .ok_or_else(|| {
                        Error::new(ErrorKind::NotFound, "supported mime-type is not found")
                    })?;

                (
                    selection
                        .receive(mime_type.to_string())
                        .map_err(|err| match err {
                            DataOfferError::InvalidReceive => {
                                Error::other("offer is not ready yet")
                            }
                            DataOfferError::Io(err) => err,
                        })?,
                    mime_type,
                )
            }
            SelectionTarget::Primary => {
                let selection = seat
                    .primary_device
                    .as_ref()
                    .and_then(|data| data.data().selection_offer())
                    .ok_or_else(|| Error::other("selection is empty"))?;

                let mime_type = selection
                    .with_mime_types(MimeType::find_allowed)
                    .ok_or_else(|| {
                        Error::new(ErrorKind::NotFound, "supported mime-type is not found")
                    })?;

                (selection.receive(mime_type.to_string())?, mime_type)
            }
        };

        // Mark FD as non-blocking so we won't block ourselves.
        set_non_blocking(read_pipe.as_raw_fd())?;

        let mut reader_buffer = [0; 4096];
        let mut content = Vec::new();
        let read_id = self.next_selection_read;
        self.next_selection_read += 1;
        let registration = self
            .loop_handle
            .insert_source(read_pipe, move |_, file, state| {
                let file = unsafe { file.get_mut() };
                let result = loop {
                    match file.read(&mut reader_buffer) {
                        Ok(0) => {
                            let utf8 = String::from_utf8_lossy(&content);
                            let content = match utf8 {
                                Cow::Borrowed(_) => {
                                    // Don't clone the read data.
                                    let mut to_send = Vec::new();
                                    mem::swap(&mut content, &mut to_send);
                                    String::from_utf8(to_send).unwrap()
                                }
                                Cow::Owned(content) => content,
                            };

                            // Post-process the content according to mime type.
                            let content = match mime_type {
                                MimeType::TextPlainUtf8 | MimeType::TextPlain => {
                                    normalize_to_lf(content)
                                }
                                MimeType::Utf8String => content,
                            };

                            break Ok(content);
                        }
                        Ok(n) => content.extend_from_slice(&reader_buffer[..n]),
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            return PostAction::Continue;
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(err) => break Err(err),
                    };
                };
                if let Some(read) = state
                    .seats
                    .get_mut(&latest)
                    .and_then(|seat| seat.selection_reads.remove(&read_id))
                {
                    let _ = read.reply.send(result);
                }
                PostAction::Remove
            })
            .map_err(|error| Error::from(error.error))?;
        seat.selection_reads.insert(
            read_id,
            SelectionRead {
                registration,
                reply: reply.clone(),
            },
        );

        Ok(())
    }

    fn send_selection_bytes(&self, contents: Rc<[u8]>, write_pipe: WritePipe, mime: String) {
        // We can only send strings, so don't do anything with the mime-type.
        if MimeType::find_allowed(&[mime]).is_none() {
            return;
        }

        // Mark FD as non-blocking so we won't block ourselves.
        if set_non_blocking(write_pipe.as_raw_fd()).is_err() {
            return;
        }

        let mut written = 0;
        let _ = self
            .loop_handle
            .insert_source(write_pipe, move |_, file, _| {
                let file = unsafe { file.get_mut() };
                loop {
                    match file.write(&contents[written..]) {
                        Ok(n) if written + n == contents.len() => {
                            written += n;
                            break PostAction::Remove;
                        }
                        Ok(n) => written += n,
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            break PostAction::Continue;
                        }
                        Err(_) => break PostAction::Remove,
                    }
                }
            });
    }

    fn add_seat(&mut self, seat: &WlSeat) {
        self.seats
            .entry(seat.id())
            .or_insert_with(|| ClipboardSeatState {
                data_device: self
                    .data_device_manager_state
                    .as_ref()
                    .map(|manager| manager.get_data_device(&self.queue_handle, seat)),
                keyboard: None,
                pointer: None,
                primary_device: None,
                selection_reads: HashMap::new(),
                has_focus: false,
                latest_serial: 0,
            });
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        self.add_seat(&seat);
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        let Some(seat_state) = self.seats.get_mut(&seat.id()) else {
            return;
        };

        match capability {
            Capability::Keyboard => {
                seat_state.keyboard = Some(seat.get_keyboard(qh, seat.id()));
                seat_state.primary_device = self
                    .primary_selection_manager_state
                    .as_ref()
                    .map(|mgr| mgr.get_selection_device(qh, &seat));
            }
            Capability::Pointer => {
                seat_state.pointer = self.seat_state.get_pointer(qh, &seat).ok();
            }
            _ => (),
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        let Some(seat_state) = self.seats.get_mut(&seat.id()) else {
            return;
        };
        match capability {
            Capability::Keyboard => {
                seat_state.has_focus = false;
                seat_state.latest_serial = 0;
                seat_state.primary_device = None;

                if let Some(keyboard) = seat_state.keyboard.take() {
                    if keyboard.version() >= 3 {
                        keyboard.release()
                    }
                }
            }
            Capability::Pointer => {
                if let Some(pointer) = seat_state.pointer.take() {
                    if pointer.version() >= 3 {
                        pointer.release()
                    }
                }
            }
            _ => (),
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        if self.latest_seat.as_ref() == Some(&seat.id()) {
            self.latest_seat = None;
        }
        if let Some(mut previous) = self.seats.remove(&seat.id()) {
            for read in previous.selection_reads.drain().map(|(_, read)| read) {
                self.loop_handle.remove(read.registration);
                let _ = read.reply.send(Err(Error::other("clipboard seat removed")));
            }
            if let Some(device) = &previous.data_device {
                self.file_drags.leave(device.inner());
            }
        }
        if seat.version() >= 5 {
            seat.release();
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.seats.clear();
        for seat in self.seat_state.seats() {
            if seat.version() >= 5 {
                seat.release();
            }
        }
    }
}

impl PointerHandler for State {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        let Some(data) = pointer.data::<PointerData>() else {
            return;
        };
        let seat_id = data.seat().id();
        let seat_state = match self.seats.get_mut(&seat_id) {
            Some(seat_state) if seat_state.pointer.as_ref() == Some(pointer) => seat_state,
            _ => return,
        };

        let mut updated_serial = false;
        for event in events {
            match event.kind {
                PointerEventKind::Press { serial, .. }
                | PointerEventKind::Release { serial, .. } => {
                    updated_serial = true;
                    seat_state.latest_serial = serial;
                }
                _ => (),
            }
        }

        // Only update the seat we're using when the serial got updated.
        if updated_serial {
            self.latest_seat = Some(seat_id);
        }
    }
}

impl DataDeviceHandler for State {
    fn enter(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        _: f64,
        _: f64,
        surface: &WlSurface,
    ) {
        self.file_drags.enter(conn, device, surface);
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        self.file_drags.leave(device);
    }

    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
    ) {
        self.file_drags.motion(device, [x, y]);
    }

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        self.file_drags.drop_performed(device);
    }

    // The selection is finished and ready to be used.
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
}

impl DataSourceHandler for State {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        write_pipe: WritePipe,
    ) {
        if let Some((_, contents)) = self
            .data_sources
            .iter()
            .find(|(known, _)| known.inner() == source)
        {
            self.send_selection_bytes(contents.clone(), write_pipe, mime);
        }
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, deleted: &WlDataSource) {
        self.data_sources
            .retain(|(source, _)| source.inner() != deleted)
    }

    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
}

impl DataOfferHandler for State {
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
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl ProvidesRegistryState for State {
    registry_handlers![SeatState];

    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
}

impl PrimarySelectionDeviceHandler for State {
    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionDeviceV1,
    ) {
    }
}

impl PrimarySelectionSourceHandler for State {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
        mime: String,
        write_pipe: WritePipe,
    ) {
        if let Some((_, contents)) = self
            .primary_sources
            .iter()
            .find(|(known, _)| known.inner() == source)
        {
            self.send_selection_bytes(contents.clone(), write_pipe, mime);
        }
    }

    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        deleted: &ZwpPrimarySelectionSourceV1,
    ) {
        self.primary_sources
            .retain(|(source, _)| source.inner() != deleted)
    }
}

impl Dispatch<WlKeyboard, ObjectId, State> for State {
    fn event(
        state: &mut State,
        keyboard: &WlKeyboard,
        event: <WlKeyboard as sctk::reexports::client::Proxy>::Event,
        data: &ObjectId,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        use sctk::reexports::client::protocol::wl_keyboard::Event as WlKeyboardEvent;
        let seat_state = match state.seats.get_mut(data) {
            Some(seat_state) if seat_state.keyboard.as_ref() == Some(keyboard) => seat_state,
            _ => return,
        };
        match event {
            WlKeyboardEvent::Key { serial, .. } | WlKeyboardEvent::Modifiers { serial, .. } => {
                seat_state.latest_serial = serial;
                state.latest_seat = Some(data.clone());
            }
            // NOTE both selections rely on keyboard focus.
            WlKeyboardEvent::Enter { serial, .. } => {
                seat_state.latest_serial = serial;
                seat_state.has_focus = true;
            }
            WlKeyboardEvent::Leave { .. } => {
                seat_state.latest_serial = 0;
                seat_state.has_focus = false;
            }
            _ => (),
        }
    }
}

delegate_seat!(State);
delegate_pointer!(State);
delegate_data_device!(State);
delegate_primary_selection!(State);
delegate_registry!(State);

#[derive(Debug, Clone, Copy)]
pub enum SelectionTarget {
    /// The target is clipboard selection.
    Clipboard,
    /// The target is primary selection.
    Primary,
}

#[derive(Debug)]
struct ClipboardSeatState {
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    data_device: Option<DataDevice>,
    primary_device: Option<PrimarySelectionDevice>,
    selection_reads: HashMap<u64, SelectionRead>,
    has_focus: bool,

    /// The latest serial used to set the selection content.
    latest_serial: u32,
}

#[derive(Debug)]
struct SelectionRead {
    registration: RegistrationToken,
    reply: SelectionReply,
}

impl Drop for ClipboardSeatState {
    fn drop(&mut self) {
        if let Some(keyboard) = self.keyboard.take() {
            if keyboard.version() >= 3 {
                keyboard.release();
            }
        }

        if let Some(pointer) = self.pointer.take() {
            if pointer.version() >= 3 {
                pointer.release();
            }
        }
    }
}

pub(crate) fn set_non_blocking(raw_fd: RawFd) -> std::io::Result<()> {
    let flags = unsafe { libc::fcntl(raw_fd, libc::F_GETFL) };

    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let result = unsafe { libc::fcntl(raw_fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if result < 0 {
        return Err(std::io::Error::last_os_error());
    }

    Ok(())
}
