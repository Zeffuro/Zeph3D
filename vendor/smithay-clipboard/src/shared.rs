use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Condvar, LazyLock, Mutex};

use sctk::reexports::calloop::channel::Sender;

use crate::worker::{Command, Worker};

static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::default);

pub(crate) struct SharedWorker {
    display: usize,
    pub(crate) sender: Sender<Command>,
}

impl SharedWorker {
    pub(crate) unsafe fn new(display: *mut c_void) -> Self {
        let key = display.addr();
        let sender = REGISTRY.acquire(key, || unsafe { Worker::new(display) });
        Self {
            display: key,
            sender,
        }
    }
}

impl Drop for SharedWorker {
    fn drop(&mut self) {
        REGISTRY.release(self.display);
    }
}

#[derive(Default)]
struct Registry {
    workers: Mutex<HashMap<usize, Option<DisplayWorker>>>,
    stopped: Condvar,
}

struct DisplayWorker {
    worker: Worker,
    owners: usize,
}

impl Registry {
    fn acquire(&self, display: usize, start: impl FnOnce() -> Worker) -> Sender<Command> {
        let mut workers = self.workers.lock().unwrap();
        loop {
            match workers.get_mut(&display) {
                Some(Some(entry)) => {
                    entry.owners += 1;
                    return entry.worker.sender.clone();
                }
                Some(None) => workers = self.stopped.wait(workers).unwrap(),
                None => {
                    let worker = start();
                    let sender = worker.sender.clone();
                    workers.insert(display, Some(DisplayWorker { worker, owners: 1 }));
                    return sender;
                }
            }
        }
    }

    fn release(&self, display: usize) {
        let mut workers = self.workers.lock().unwrap();
        let slot = workers.get_mut(&display).unwrap();
        let entry = slot.as_mut().unwrap();
        entry.owners -= 1;
        if entry.owners > 0 {
            return;
        }

        // Keep the entry reserved until the old queue has released the borrowed display.
        let entry = slot.take().unwrap();
        drop(workers);
        entry.worker.shutdown();
        self.workers.lock().unwrap().remove(&display);
        self.stopped.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Barrier, mpsc};
    use std::thread;
    use std::time::Duration;

    use sctk::reexports::calloop::channel::{self, Channel};

    use super::*;
    use crate::Clipboard;
    use crate::state::SelectionTarget;

    fn worker(run: impl FnOnce(Channel<Command>) + Send + 'static) -> Worker {
        let (sender, requests) = channel::channel();
        Worker {
            sender,
            thread: Some(thread::spawn(move || run(requests))),
            startup_cancel: None,
        }
    }

    #[test]
    fn concurrent_owners_share_one_worker_until_final_release() {
        let registry = Registry::default();
        let (requests_tx, requests_rx) = mpsc::channel();
        let owners_ready = Barrier::new(2);
        let (first_released_tx, first_released_rx) = mpsc::channel();

        thread::scope(|scope| {
            let first = scope.spawn(|| {
                let sender = registry.acquire(1, || {
                    worker(move |requests| {
                        while let Ok(Command::Store(_, text)) = requests.recv() {
                            requests_tx.send(text).unwrap();
                        }
                    })
                });
                assert!(
                    sender
                        .send(Command::Store(SelectionTarget::Clipboard, "first".into()))
                        .is_ok()
                );
                owners_ready.wait();
                registry.release(1);
                first_released_tx.send(()).unwrap();
            });
            assert_eq!(requests_rx.recv().unwrap(), "first");

            let second = registry.acquire(1, || panic!("display already has a worker"));
            owners_ready.wait();
            first_released_rx.recv().unwrap();
            assert!(
                second
                    .send(Command::Store(SelectionTarget::Clipboard, "second".into()))
                    .is_ok()
            );
            assert_eq!(requests_rx.recv().unwrap(), "second");
            registry.release(1);
            assert!(requests_rx.recv().is_err());
            first.join().unwrap();
        });
    }

    #[test]
    fn recreate_waits_for_its_display_to_stop_and_other_displays_can_open() {
        let registry = &Registry::default();
        let (stopping_tx, stopping_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let (same_tx, same_rx) = mpsc::channel();
        let (other_tx, other_rx) = mpsc::channel();
        let _old = registry.acquire(1, || {
            worker(move |requests| {
                assert!(matches!(requests.recv(), Ok(Command::Exit)));
                stopping_tx.send(()).unwrap();
                finish_rx.recv().unwrap();
            })
        });

        thread::scope(|scope| {
            scope.spawn(move || registry.release(1));
            let limit = Duration::from_secs(5);
            stopping_rx.recv_timeout(limit).unwrap();
            scope.spawn(move || {
                let _new = registry.acquire(1, || worker(|_| {}));
                same_tx.send(()).unwrap();
                registry.release(1);
            });
            scope.spawn(move || {
                let _other = registry.acquire(2, || worker(|_| {}));
                other_tx.send(()).unwrap();
                registry.release(2);
            });

            let other_opened = other_rx.recv_timeout(limit).is_ok();
            let same_opened_early = same_rx.try_recv().is_ok();
            finish_tx.send(()).unwrap();
            assert!(other_opened);
            assert!(!same_opened_early);
            same_rx.recv_timeout(limit).unwrap();
        });
    }

    #[test]
    fn concurrent_loads_get_their_own_replies_and_disconnect_releases_waiters() {
        let display = 1;
        let sender = REGISTRY.acquire(display, || {
            worker(|requests| {
                let mut replies = Vec::new();
                for _ in 0..2 {
                    let Ok(Command::Load(target, reply)) = requests.recv() else {
                        panic!("expected selection load");
                    };
                    let text = match target {
                        SelectionTarget::Clipboard => "clipboard",
                        SelectionTarget::Primary => "primary",
                    };
                    replies.push((reply, text));
                }
                for (reply, text) in replies.into_iter().rev() {
                    reply.send(Ok(text.into())).unwrap();
                }
                assert!(matches!(requests.recv(), Ok(Command::Load(..))));
            })
        });
        let first = Clipboard {
            worker: SharedWorker { display, sender },
        };
        let sender = REGISTRY.acquire(display, || panic!("display already has a worker"));
        let second = Clipboard {
            worker: SharedWorker { display, sender },
        };

        thread::scope(|scope| {
            let clipboard = scope.spawn(|| first.load());
            let primary = scope.spawn(|| second.load_primary());
            assert_eq!(clipboard.join().unwrap().unwrap(), "clipboard");
            assert_eq!(primary.join().unwrap().unwrap(), "primary");
        });
        assert_eq!(second.load().unwrap_err().to_string(), "clipboard is dead.");
    }
}
