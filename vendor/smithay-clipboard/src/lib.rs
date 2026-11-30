//! Smithay Clipboard
//!
//! Provides access to the Wayland clipboard for gui applications. The user
//! should have surface around.

#![deny(clippy::all, clippy::if_not_else, clippy::enum_glob_use)]
use std::ffi::c_void;
use std::io::{Error, Result};
use std::sync::mpsc;

use crate::shared::SharedWorker;
use crate::state::SelectionTarget;
use crate::worker::Command;

mod file_drag;
mod mime;
mod shared;
mod state;
mod worker;

pub use file_drag::{FileDragContext, FileDragSubscription, FileDragUpdates, PositionedFiles};

/// Access to a Wayland clipboard.
pub struct Clipboard {
    worker: SharedWorker,
}

impl Clipboard {
    /// Creates a clipboard backed by the shared worker and event queue for this display.
    ///
    /// # Safety
    ///
    /// `display` must be a valid `*mut wl_display` pointer, and it must remain
    /// valid until this `Clipboard` has been dropped. Clipboard operations and
    /// disposal must occur outside the worker's file drag wake callbacks.
    pub unsafe fn new(display: *mut c_void) -> Self {
        Self {
            worker: unsafe { SharedWorker::new(display) },
        }
    }

    /// Load clipboard data.
    ///
    /// Loads content from a clipboard on a last observed seat.
    pub fn load(&self) -> Result<String> {
        self.load_selection(SelectionTarget::Clipboard)
    }

    /// Store to a clipboard.
    ///
    /// Stores to a clipboard on a last observed seat.
    pub fn store<T: Into<String>>(&self, text: T) {
        let _ = self
            .worker
            .sender
            .send(Command::Store(SelectionTarget::Clipboard, text.into()));
    }

    /// Load primary clipboard data.
    ///
    /// Loads content from a  primary clipboard on a last observed seat.
    pub fn load_primary(&self) -> Result<String> {
        self.load_selection(SelectionTarget::Primary)
    }

    /// Store to a primary clipboard.
    ///
    /// Stores to a primary clipboard on a last observed seat.
    pub fn store_primary<T: Into<String>>(&self, text: T) {
        let _ = self
            .worker
            .sender
            .send(Command::Store(SelectionTarget::Primary, text.into()));
    }

    fn load_selection(&self, target: SelectionTarget) -> Result<String> {
        let (reply, receiver) = mpsc::channel();
        self.worker
            .sender
            .send(Command::Load(target, reply))
            .map_err(|_| Error::other("clipboard is dead."))?;
        receiver
            .recv()
            .map_err(|_| Error::other("clipboard is dead."))?
    }
}
