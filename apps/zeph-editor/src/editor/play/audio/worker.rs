use std::{
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
};

use zeph_audio::{Mode, Playback, SourceParams};

use super::{Clip, Intent};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Phase {
    #[default]
    Idle,
    Playing,
    Paused,
    Failed,
}

impl Phase {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Report {
    pub(super) clip: Option<Arc<Clip>>,
    pub(super) phase: Phase,
    pub(super) tick: Option<u32>,
    pub(super) params: Option<SourceParams>,
    pub(super) backend: Option<Arc<str>>,
    pub(super) device_frames: u64,
    pub(super) mixed_frames: u64,
    pub(super) allocations: u64,
    pub(super) error: Option<Arc<str>>,
}

#[derive(Default)]
struct Mailbox {
    intent: Option<Intent>,
    generation: u64,
    report: Report,
    rendered: u64,
    closing: bool,
}

type Shared = (Mutex<Mailbox>, Condvar);

pub(super) struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn spawn(mode: Mode) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let owned = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("zeph-play-audio".into())
            .spawn(move || drive(&owned, mode))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub(super) fn submit(&self, intent: Option<Intent>) {
        let mut mailbox = self.shared.0.lock().unwrap();
        mailbox.intent = intent;
        mailbox.generation = mailbox.generation.wrapping_add(1);
        self.shared.1.notify_one();
    }

    pub(super) fn report(&self) -> (Report, bool) {
        let mailbox = self.shared.0.lock().unwrap();
        (
            mailbox.report.clone(),
            mailbox.rendered != mailbox.generation,
        )
    }

    pub(super) fn pending(&self) -> bool {
        let mailbox = self.shared.0.lock().unwrap();
        mailbox.rendered != mailbox.generation
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().closing = true;
        self.shared.1.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Output {
    clip: Arc<Clip>,
    playback: Playback,
    backend: Arc<str>,
}

impl Output {
    fn open(mode: Mode, intent: &Intent) -> Result<Self, zeph_audio::Error> {
        let playback = Playback::open(mode, &intent.clip.path, intent.params)?;
        let backend = Arc::from(playback.stats().backend);
        Ok(Self {
            clip: Arc::clone(&intent.clip),
            playback,
            backend,
        })
    }

    fn update(
        &mut self,
        shared: &Shared,
        generation: u64,
        intent: &Intent,
    ) -> Result<Option<Report>, zeph_audio::Error> {
        if intent.running {
            self.playback.start_device()?;
        }
        // A superseded native start may finish, but only current intent can start the source.
        {
            let mailbox = shared.0.lock().unwrap();
            if mailbox.closing || mailbox.generation != generation {
                return Ok(None);
            }
            self.playback.update(intent.params, intent.running)?;
        }
        if !intent.running {
            self.playback.stop_device()?;
        }
        let stats = self.playback.stats();
        Ok(Some(Report {
            clip: Some(Arc::clone(&self.clip)),
            phase: if intent.running {
                Phase::Playing
            } else {
                Phase::Paused
            },
            tick: Some(intent.tick),
            params: Some(intent.params),
            backend: Some(Arc::clone(&self.backend)),
            device_frames: stats.device_frames,
            mixed_frames: stats.mixed_frames,
            allocations: stats.realtime_allocation_attempts,
            error: None,
        }))
    }
}

fn drive(shared: &Shared, mode: Mode) {
    let mut generation = 0;
    let mut output: Option<Output> = None;
    let mut failure: Option<Report> = None;
    loop {
        let mailbox = shared
            .1
            .wait_while(shared.0.lock().unwrap(), |slot| {
                !slot.closing && slot.generation == generation
            })
            .unwrap();
        if mailbox.closing {
            return;
        }
        generation = mailbox.generation;
        let intent = mailbox.intent.clone();
        drop(mailbox);

        let clip = intent.as_ref().map(|intent| intent.clip.session);
        if output.as_ref().map(|output| output.clip.session) != clip {
            output = None;
        }
        if failure
            .as_ref()
            .and_then(|report| report.clip.as_ref())
            .map(|clip| clip.session)
            != clip
        {
            failure = None;
        }
        let report = if let Some(error) = &failure {
            error.clone()
        } else if let Some(intent) = &intent {
            let result = match &mut output {
                Some(_) => Ok(()),
                None => Output::open(mode, intent).map(|opened| output = Some(opened)),
            };
            let result = result.and_then(|()| {
                let mailbox = shared.0.lock().unwrap();
                if mailbox.closing || mailbox.generation != generation {
                    return Ok(None);
                }
                drop(mailbox);
                output
                    .as_mut()
                    .expect("opened audio")
                    .update(shared, generation, intent)
            });
            match result {
                Ok(Some(report)) => report,
                Ok(None) => continue,
                Err(error) => {
                    output = None;
                    let report = Report {
                        clip: Some(Arc::clone(&intent.clip)),
                        phase: Phase::Failed,
                        error: Some(Arc::from(error.to_string())),
                        ..Report::default()
                    };
                    failure = Some(report.clone());
                    report
                }
            }
        } else {
            Report::default()
        };
        let mut mailbox = shared.0.lock().unwrap();
        if mailbox.generation == generation {
            mailbox.report = report;
            mailbox.rendered = generation;
        }
    }
}
