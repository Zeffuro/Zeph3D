use std::ffi::c_void;
use std::io::Result;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread::{Builder, JoinHandle};

use sctk::reexports::calloop::EventLoop;
use sctk::reexports::calloop::channel::{self, Channel, Sender};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::reexports::client::Connection;
use sctk::reexports::client::backend::Backend;
use sctk::reexports::client::globals::registry_queue_init_with_cancel;

use crate::state::{SelectionTarget, State};

pub(crate) struct Worker {
    pub(crate) sender: Sender<Command>,
    pub(crate) thread: Option<JoinHandle<()>>,
    pub(crate) startup_cancel: Option<UnixStream>,
}

impl Worker {
    pub(crate) unsafe fn new(display: *mut c_void) -> Self {
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);
        let (sender, requests) = channel::channel();
        let Ok((cancel_rx, cancel_tx)) = UnixStream::pair() else {
            return Self {
                sender,
                thread: None,
                startup_cancel: None,
            };
        };
        let thread = Builder::new()
            .name("smithay-clipboard".into())
            .spawn(move || run(connection, requests, cancel_rx))
            .ok();
        let startup_cancel = thread.as_ref().map(|_| cancel_tx);
        Self {
            sender,
            thread,
            startup_cancel,
        }
    }

    pub(crate) fn shutdown(mut self) {
        drop(self.startup_cancel.take());
        let _ = self.sender.send(Command::Exit);
        if let Some(thread) = self.thread {
            let _ = thread.join();
        }
    }
}

pub(crate) type SelectionReply = mpsc::Sender<Result<String>>;

pub(crate) enum Command {
    Store(SelectionTarget, String),
    Load(SelectionTarget, SelectionReply),
    Exit,
}

fn run(connection: Connection, requests: Channel<Command>, cancel: UnixStream) {
    let Ok(mut event_loop) = EventLoop::<State>::try_new() else {
        return;
    };
    let Ok(Some((globals, queue))) = registry_queue_init_with_cancel(&connection, cancel.as_fd())
    else {
        return;
    };
    drop(cancel);
    let loop_handle = event_loop.handle();
    let queue_handle = queue.handle();

    let commands = loop_handle.insert_source(requests, |event, _, state| {
        if let channel::Event::Msg(command) = event {
            match command {
                Command::Store(target, contents) => {
                    state.store_selection(target, contents);
                }
                Command::Load(target, reply) => {
                    if let Err(error) = state.load_selection(target, &reply) {
                        let _ = reply.send(Err(error));
                    }
                }
                Command::Exit => state.exit = true,
            }
        }
    });
    let source = WaylandSource::new(connection.clone(), queue).insert(loop_handle.clone());

    let state = match (commands, source) {
        (Ok(_), Ok(_)) => State::new(&globals, &queue_handle, loop_handle),
        _ => None,
    };
    if let Some(mut state) = state {
        while !state.exit {
            if event_loop.dispatch(None, &mut state).is_err() {
                break;
            }
        }
    }

    // Pending transfer callbacks can destroy offers when dropped.
    drop(event_loop);
    globals.destroy();
    let _ = connection.flush();
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    use super::*;

    #[test]
    fn shutdown_releases_registry_wait_and_queued_loads_with_peer_open() {
        let (client, mut compositor) = UnixStream::pair().unwrap();
        let connection = Connection::from_socket(client).unwrap();
        let worker = unsafe { Worker::new(connection.backend().display_ptr().cast()) };
        let timeout = Duration::from_secs(2);
        compositor.set_read_timeout(Some(timeout)).unwrap();
        let mut startup = [0; 24];
        compositor.read_exact(&mut startup).unwrap();
        assert_eq!(
            u32::from_ne_bytes(startup[4..8].try_into().unwrap()),
            (12 << 16) | 1
        );
        assert_eq!(
            u32::from_ne_bytes(startup[16..20].try_into().unwrap()),
            12 << 16
        );

        let (clipboard, clipboard_reply) = mpsc::channel();
        let (primary, primary_reply) = mpsc::channel();
        worker
            .sender
            .send(Command::Load(SelectionTarget::Clipboard, clipboard))
            .ok()
            .unwrap();
        worker
            .sender
            .send(Command::Load(SelectionTarget::Primary, primary))
            .ok()
            .unwrap();

        let (done, joined) = mpsc::channel();
        let shutdown = Builder::new()
            .spawn(move || {
                worker.shutdown();
                done.send(()).unwrap();
            })
            .unwrap();
        let result = joined.recv_timeout(timeout);
        let clipboard_result = clipboard_reply.try_recv();
        let primary_result = primary_reply.try_recv();
        drop(compositor);
        shutdown.join().unwrap();
        assert!(result.is_ok(), "worker remained blocked with peer open");
        assert!(matches!(
            clipboard_result,
            Err(mpsc::TryRecvError::Disconnected)
        ));
        assert!(matches!(
            primary_result,
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn compositor_disconnect_during_registry_init_drops_queued_replies() {
        let (client, mut compositor) = UnixStream::pair().unwrap();
        let connection = Connection::from_socket(client).unwrap();
        let worker = unsafe { Worker::new(connection.backend().display_ptr().cast()) };
        let (clipboard, clipboard_reply) = mpsc::channel();
        let (primary, primary_reply) = mpsc::channel();
        assert!(
            worker
                .sender
                .send(Command::Load(SelectionTarget::Clipboard, clipboard))
                .is_ok()
        );
        assert!(
            worker
                .sender
                .send(Command::Load(SelectionTarget::Primary, primary))
                .is_ok()
        );

        let timeout = Duration::from_secs(5);
        compositor.set_read_timeout(Some(timeout)).unwrap();
        let mut request_header = [0; 8];
        compositor.read_exact(&mut request_header).unwrap();
        drop(compositor);

        assert!(matches!(
            clipboard_reply.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(matches!(
            primary_reply.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        worker.shutdown();
    }
}
