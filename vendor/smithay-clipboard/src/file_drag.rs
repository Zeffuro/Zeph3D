use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use sctk::data_device_manager::data_device::DataDeviceData;
use sctk::data_device_manager::data_offer::DragOffer;
use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use sctk::reexports::calloop::{LoopHandle, PostAction, RegistrationToken};
use sctk::reexports::client::protocol::wl_data_device::WlDataDevice;
use sctk::reexports::client::protocol::wl_data_device_manager::DndAction;
use sctk::reexports::client::protocol::wl_surface::WlSurface;
use sctk::reexports::client::{Connection, Proxy};
use url::Url;
use wayland_backend::client::ObjectId;

use crate::state::{State, set_non_blocking};

const MIME: &str = "text/uri-list";
const MAX_URI_LIST_BYTES: usize = 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct PositionedFiles {
    pub id: u64,
    pub context_generation: u64,
    pub logical_position: [f64; 2],
    pub paths: Arc<[PathBuf]>,
}

#[derive(Default)]
pub struct FileDragUpdates {
    pub hovered: Option<PositionedFiles>,
    pub dropped: VecDeque<PositionedFiles>,
}

struct Inbox {
    updates: Mutex<FileDragUpdates>,
    context: FileDragContext,
    wake: Box<dyn Fn() + Send + Sync>,
}

#[derive(Clone, Default)]
pub struct FileDragContext(Arc<AtomicU64>);

impl FileDragContext {
    pub fn generation(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    pub fn invalidate(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

type SurfaceKey = (usize, usize);

fn subscriptions() -> &'static Mutex<HashMap<SurfaceKey, Weak<Inbox>>> {
    static SUBSCRIPTIONS: OnceLock<Mutex<HashMap<SurfaceKey, Weak<Inbox>>>> = OnceLock::new();
    SUBSCRIPTIONS.get_or_init(Default::default)
}

/// Subscribe to drags delivered to one existing Wayland window.
pub struct FileDragSubscription {
    key: SurfaceKey,
    inbox: Arc<Inbox>,
}

impl FileDragSubscription {
    /// Pass handles from the same live Wayland window, and drop this subscription
    /// before destroying that window. The handles are compared as opaque identities.
    /// The wake callback runs on the clipboard worker, so it must return promptly.
    pub fn new(
        display: NonNull<c_void>,
        surface: NonNull<c_void>,
        context: FileDragContext,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let key = (display.as_ptr() as usize, surface.as_ptr() as usize);
        let inbox = Arc::new(Inbox {
            updates: Mutex::default(),
            context,
            wake: Box::new(wake),
        });
        subscriptions()
            .lock()
            .unwrap()
            .insert(key, Arc::downgrade(&inbox));
        Self { key, inbox }
    }

    /// Take completed releases and read the latest hold without losing it on redraw.
    pub fn updates(&self) -> FileDragUpdates {
        let mut pending = self.inbox.updates.lock().unwrap();
        FileDragUpdates {
            hovered: pending.hovered.clone(),
            dropped: std::mem::take(&mut pending.dropped),
        }
    }
}

impl Drop for FileDragSubscription {
    fn drop(&mut self) {
        let mut subscriptions = subscriptions().lock().unwrap();
        if subscriptions
            .get(&self.key)
            .is_some_and(|entry| entry.ptr_eq(&Arc::downgrade(&self.inbox)))
        {
            subscriptions.remove(&self.key);
        }
    }
}

fn inbox_for(conn: &Connection, surface: &WlSurface) -> Option<Weak<Inbox>> {
    let key = (
        conn.backend().display_ptr() as usize,
        surface.id().as_ptr() as usize,
    );
    subscriptions().lock().unwrap().get(&key).cloned()
}

pub(crate) struct FileDrags {
    loop_handle: LoopHandle<'static, State>,
    active: HashMap<ObjectId, Rc<RefCell<Transfer>>>,
}

struct Transfer {
    id: u64,
    context_generation: u64,
    inbox: Weak<Inbox>,
    offer: DragOffer,
    position: [f64; 2],
    release: Option<[f64; 2]>,
    paths: Option<Arc<[PathBuf]>>,
    reader: Option<RegistrationToken>,
    deadline: Option<RegistrationToken>,
}

impl FileDrags {
    pub(crate) fn new(loop_handle: LoopHandle<'static, State>) -> Self {
        Self {
            loop_handle,
            active: HashMap::new(),
        }
    }

    pub(crate) fn enter(&mut self, conn: &Connection, device: &WlDataDevice, surface: &WlSurface) {
        self.leave(device);
        let Some(inbox) = inbox_for(conn, surface) else {
            return;
        };
        let Some(context_generation) = inbox.upgrade().map(|inbox| inbox.context.generation())
        else {
            return;
        };
        let Some(offer) = drag_offer(device) else {
            return;
        };
        if !offer.with_mime_types(|types| types.iter().any(|mime| mime == MIME)) {
            return;
        }

        offer.accept_mime_type(offer.serial, Some(MIME.into()));
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let transfer = Rc::new(RefCell::new(Transfer {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            context_generation,
            inbox,
            position: [offer.x, offer.y],
            release: None,
            offer,
            paths: None,
            reader: None,
            deadline: None,
        }));
        if self.read_on_enter(&transfer).is_some() {
            self.active.insert(device.id(), transfer);
        } else {
            let offer = &transfer.borrow().offer;
            offer.accept_mime_type(offer.serial, None);
        }
    }

    fn read_on_enter(&self, transfer: &Rc<RefCell<Transfer>>) -> Option<()> {
        let pipe = transfer.borrow().offer.receive(MIME.into()).ok()?;
        set_non_blocking(pipe.as_raw_fd()).ok()?;
        let mut bytes = Vec::new();
        let mut chunk = [0; 4096];
        let handle = self.loop_handle.downgrade();
        let pending = transfer.clone();
        let reader = self
            .loop_handle
            .insert_source(pipe, move |_, file, _| {
                // This borrow only reads the pipe without replacing it.
                let file = unsafe { file.get_mut() };
                loop {
                    match file.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(size) if bytes.len() + size <= MAX_URI_LIST_BYTES => {
                            bytes.extend_from_slice(&chunk[..size]);
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            return PostAction::Continue;
                        }
                        Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                        _ => {
                            bytes.clear();
                            break;
                        }
                    }
                }
                let mut pending = pending.borrow_mut();
                pending.reader = None;
                if let (Some(deadline), Some(handle)) = (pending.deadline.take(), handle.upgrade())
                {
                    handle.remove(deadline);
                }
                pending.received(parse_uris(&bytes));
                PostAction::Remove
            })
            .ok()?;
        transfer.borrow_mut().reader = Some(reader);
        let handle = self.loop_handle.downgrade();
        let pending = transfer.clone();
        match self
            .loop_handle
            .insert_source(Timer::from_duration(READ_TIMEOUT), move |_, _, _| {
                let mut pending = pending.borrow_mut();
                pending.deadline = None;
                if let (Some(reader), Some(handle)) = (pending.reader.take(), handle.upgrade()) {
                    handle.remove(reader);
                }
                pending.received(Arc::from([]));
                TimeoutAction::Drop
            }) {
            Ok(deadline) => transfer.borrow_mut().deadline = Some(deadline),
            Err(_) => {
                self.loop_handle.remove(reader);
                return None;
            }
        }
        Some(())
    }

    pub(crate) fn motion(&mut self, device: &WlDataDevice, position: [f64; 2]) {
        if let Some(transfer) = self.active.get(&device.id()) {
            let mut transfer = transfer.borrow_mut();
            transfer.position = position;
            transfer.preview();
        }
    }

    pub(crate) fn leave(&mut self, device: &WlDataDevice) {
        if let Some(transfer) = self.active.remove(&device.id()) {
            self.cancel(&mut transfer.borrow_mut());
        }
    }

    pub(crate) fn drop_performed(&mut self, device: &WlDataDevice) {
        let offer = device
            .data::<DataDeviceData>()
            .and_then(DataDeviceData::take_dropped_offer);
        let Some(transfer) = self.active.remove(&device.id()) else {
            if let Some(offer) = offer {
                offer.destroy();
            }
            return;
        };
        let mut transfer = transfer.borrow_mut();
        let Some(offer) = offer else {
            self.cancel(&mut transfer);
            return;
        };
        if offer.inner().version() >= 3 && offer.selected_action != DndAction::Copy {
            self.cancel(&mut transfer);
            offer.destroy();
            return;
        }
        transfer.offer = offer;
        transfer.release = Some([transfer.offer.x, transfer.offer.y]);
        transfer.clear_preview();
        transfer.complete();
    }

    fn cancel(&self, transfer: &mut Transfer) {
        for token in [transfer.reader.take(), transfer.deadline.take()]
            .into_iter()
            .flatten()
        {
            self.loop_handle.remove(token);
        }
        transfer.clear_preview();
    }
}

impl Drop for FileDrags {
    fn drop(&mut self) {
        for transfer in self.active.values() {
            self.cancel(&mut transfer.borrow_mut());
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if self.release.is_some() && self.offer.inner().is_alive() {
            self.offer.destroy();
        }
    }
}

fn drag_offer(device: &WlDataDevice) -> Option<DragOffer> {
    device.data::<DataDeviceData>()?.drag_offer()
}

impl Transfer {
    fn received(&mut self, paths: Arc<[PathBuf]>) {
        if paths.is_empty() && self.release.is_none() {
            self.offer.accept_mime_type(self.offer.serial, None);
        }
        self.paths = Some(paths);
        if self.release.is_some() {
            self.complete();
        } else {
            self.preview();
        }
    }

    fn preview(&self) {
        if let Some(files) = self.positioned_files(self.position) {
            self.notify(|updates| updates.hovered = Some(files));
        }
    }

    fn clear_preview(&self) {
        self.notify(|updates| {
            if updates
                .hovered
                .as_ref()
                .is_some_and(|hover| hover.id == self.id)
            {
                updates.hovered = None;
            }
        });
    }

    fn complete(&self) {
        let Some(position) = self.release else { return };
        if self.paths.is_none() {
            return;
        }
        let files = self.positioned_files(position);
        if self.offer.inner().is_alive() {
            if files.is_some() {
                self.offer.finish();
            }
            self.offer.destroy();
        }
        if let Some(files) = files {
            self.notify(|updates| updates.dropped.push_back(files));
        }
    }

    fn positioned_files(&self, logical_position: [f64; 2]) -> Option<PositionedFiles> {
        let paths = self.paths.as_ref()?.clone();
        let inbox = self.inbox.upgrade()?;
        (!paths.is_empty() && self.context_generation == inbox.context.generation()).then_some(
            PositionedFiles {
                id: self.id,
                context_generation: self.context_generation,
                logical_position,
                paths,
            },
        )
    }

    fn notify(&self, update: impl FnOnce(&mut FileDragUpdates)) {
        if let Some(inbox) = self.inbox.upgrade() {
            update(&mut inbox.updates.lock().unwrap());
            (inbox.wake)();
        }
    }
}

fn parse_uris(bytes: &[u8]) -> Arc<[PathBuf]> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Arc::from([]);
    };
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| Url::parse(line).ok())
        .filter(|url| url.scheme() == "file" && url.host().is_none())
        .filter_map(|url| url.to_file_path().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_list_keeps_local_files_in_order() {
        let files = parse_uris(b"# comment\r\nfile:///tmp/a%20b.glb\r\nhttps://example.org/a.png\r\nfile://host/tmp/remote.png\r\nfile://localhost/tmp/c.png\r\n");
        assert_eq!(
            &*files,
            &[PathBuf::from("/tmp/a b.glb"), PathBuf::from("/tmp/c.png")]
        );
    }
}
