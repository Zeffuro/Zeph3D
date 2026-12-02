use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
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
    pub(super) button_cues: u64,
    pub(super) button_active: bool,
    pub(super) cue_error: Option<Arc<str>>,
}

#[derive(Default)]
struct Mailbox {
    intent: Option<Intent>,
    generation: u64,
    report: Report,
    rendered: u64,
    closing: bool,
    reset: u64,
    cues: VecDeque<PathBuf>,
    muted: bool,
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
        self.submit_transport(intent, true);
    }

    pub(super) fn retire_stream(&self) {
        self.submit_transport(None, false);
    }

    fn submit_transport(&self, intent: Option<Intent>, reset: bool) {
        let mut mailbox = self.shared.0.lock().unwrap();
        if intent.is_none() && reset {
            mailbox.reset = mailbox.reset.wrapping_add(1);
            mailbox.cues.clear();
        }
        mailbox.intent = intent;
        mailbox.generation = mailbox.generation.wrapping_add(1);
        self.shared.1.notify_one();
    }

    pub(super) fn cue(&self, path: PathBuf, muted: bool) {
        let mut mailbox = self.shared.0.lock().unwrap();
        if mailbox.cues.len() == zeph_ui::MAX_BUTTON_SOUND_EVENTS {
            mailbox.cues.pop_front();
        }
        mailbox.muted = muted;
        mailbox.cues.push_back(path);
        mailbox.generation = mailbox.generation.wrapping_add(1);
        self.shared.1.notify_one();
    }

    pub(super) fn mute(&self, muted: bool) {
        let mut mailbox = self.shared.0.lock().unwrap();
        if mailbox.muted != muted {
            mailbox.muted = muted;
            mailbox.generation = mailbox.generation.wrapping_add(1);
            self.shared.1.notify_one();
        }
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
    clip: Option<Arc<Clip>>,
    playback: Playback,
    backend: Arc<str>,
}

impl Output {
    fn open(mode: Mode) -> Result<Self, zeph_audio::Error> {
        let playback = Playback::empty(mode)?;
        let backend = Arc::from(playback.stats().backend);
        Ok(Self {
            clip: None,
            playback,
            backend,
        })
    }

    fn transition(&mut self, intent: Option<&Intent>) -> Result<(), zeph_audio::Error> {
        if let Some(intent) = intent {
            self.playback.set_stream(&intent.clip.path, intent.params)?;
            self.clip = Some(Arc::clone(&intent.clip));
        } else {
            self.playback.clear_stream()?;
            self.clip = None;
        }
        Ok(())
    }

    fn update_stream(
        &mut self,
        shared: &Shared,
        generation: u64,
        intent: &Intent,
    ) -> Result<bool, zeph_audio::Error> {
        if intent.running {
            self.playback.start_device()?;
        }
        // A superseded native start may finish, but only current intent can start the source.
        {
            let mailbox = shared.0.lock().unwrap();
            if mailbox.closing || mailbox.generation != generation {
                return Ok(false);
            }
            self.playback.update(intent.params, intent.running)?;
        }
        Ok(true)
    }

    fn cue(&mut self, bytes: &[u8], muted: bool) -> anyhow::Result<()> {
        self.playback.start_device()?;
        self.playback
            .play_cue(bytes, if muted { 0.0 } else { 1.0 })?;
        Ok(())
    }

    fn report(&self, intent: Option<&Intent>) -> Report {
        let stats = self.playback.stats();
        Report {
            clip: self.clip.clone(),
            phase: if intent.is_some_and(|intent| intent.running) {
                Phase::Playing
            } else if intent.is_some() {
                Phase::Paused
            } else {
                Phase::Idle
            },
            tick: intent.map(|intent| intent.tick),
            params: intent.map(|intent| intent.params),
            backend: Some(Arc::clone(&self.backend)),
            device_frames: stats.device_frames,
            mixed_frames: stats.mixed_frames,
            allocations: stats.realtime_allocation_attempts,
            ..Report::default()
        }
    }
}

fn drive(shared: &Shared, mode: Mode) {
    let mut generation = 0;
    let mut reset = 0;
    let mut output: Option<Output> = None;
    let mut failure: Option<Report> = None;
    let mut buttons_playing = false;
    let mut button_cues = 0_u64;
    let mut cue_error = None;
    let mut settled_cue_stats = None;
    let mut current_mute = false;
    loop {
        let pending = |slot: &mut Mailbox| !slot.closing && slot.generation == generation;
        let lock = shared.0.lock().unwrap();
        let mut mailbox = if buttons_playing {
            shared
                .1
                .wait_timeout_while(lock, Duration::from_millis(32), pending)
                .unwrap()
                .0
        } else {
            shared.1.wait_while(lock, pending).unwrap()
        };
        if mailbox.closing {
            return;
        }
        generation = mailbox.generation;
        let next_reset = mailbox.reset;
        let intent = mailbox.intent.clone();
        let cues = std::mem::take(&mut mailbox.cues);
        let muted = mailbox.muted;
        drop(mailbox);
        if reset != next_reset {
            reset = next_reset;
            output = None;
            failure = None;
            button_cues = 0;
            cue_error = None;
            settled_cue_stats = None;
        }

        let clip = intent.as_ref().map(|intent| intent.clip.session);
        if let Some(active) = &mut output
            && active.clip.as_ref().map(|clip| clip.session) != clip
        {
            if buttons_playing {
                if let Err(error) = active.transition(intent.as_ref()) {
                    active.clip = None;
                    failure = intent.as_ref().map(|intent| stream_failure(intent, error));
                }
            } else {
                output = None;
            }
        }
        if failure
            .as_ref()
            .and_then(|report| report.clip.as_ref())
            .map(|clip| clip.session)
            != clip
        {
            failure = None;
        }
        if let Some(intent) = &intent
            && failure.is_none()
        {
            let result = if let Some(active) = &mut output {
                active.update_stream(shared, generation, intent)
            } else {
                Output::open(mode).and_then(|mut opened| {
                    opened.transition(Some(intent))?;
                    let updated = opened.update_stream(shared, generation, intent)?;
                    output = Some(opened);
                    Ok(updated)
                })
            };
            if let Err(error) = result {
                failure = Some(stream_failure(intent, error));
                if let Some(active) = &mut output {
                    let _ = active.transition(None);
                }
            }
        }
        for path in cues {
            if shared.0.lock().unwrap().reset != reset {
                break;
            }
            match play_cue(&mut output, mode, &path, muted) {
                Ok(()) => button_cues = button_cues.saturating_add(1),
                Err(error) => {
                    cue_error = Some(Arc::from(format!("{}: {error:#}", path.display())));
                }
            }
        }
        buttons_playing = false;
        if let Some(active) = &mut output {
            if current_mute != muted {
                let _ = active.playback.set_cues_muted(muted);
            }
            buttons_playing = active.playback.reap_cues().unwrap_or(false);
            if !buttons_playing && !intent.as_ref().is_some_and(|intent| intent.running) {
                if let Err(error) = active.playback.stop_device() {
                    failure = intent.as_ref().map(|intent| stream_failure(intent, error));
                }
                if active.clip.is_none() {
                    if button_cues > 0 {
                        settled_cue_stats = Some(active.report(None));
                    }
                    output = None;
                }
            }
        }
        current_mute = muted;
        let mut report = failure
            .clone()
            .or_else(|| output.as_ref().map(|active| active.report(intent.as_ref())))
            .or_else(|| settled_cue_stats.clone())
            .unwrap_or_default();
        report.button_cues = button_cues;
        report.button_active = buttons_playing;
        report.cue_error.clone_from(&cue_error);
        let mut mailbox = shared.0.lock().unwrap();
        if mailbox.generation == generation {
            mailbox.report = report;
            mailbox.rendered = generation;
        }
    }
}

fn stream_failure(intent: &Intent, error: zeph_audio::Error) -> Report {
    Report {
        clip: Some(Arc::clone(&intent.clip)),
        phase: Phase::Failed,
        error: Some(Arc::from(error.to_string())),
        ..Report::default()
    }
}

fn play_cue(
    output: &mut Option<Output>,
    mode: Mode,
    path: &Path,
    muted: bool,
) -> anyhow::Result<()> {
    let bytes = zeph_asset::read_cue_wave(path)?;
    if output.is_none() {
        *output = Some(Output::open(mode)?);
    }
    output.as_mut().expect("opened audio").cue(&bytes, muted)
}
