use std::{path::PathBuf, sync::Arc};

use serde_json::{Value, json};
use zeph_audio::{Mode, SourceParams};
use zeph_render::{Project, SceneAudio};

use super::Editor;
use crate::preview::tick_time;

#[cfg(test)]
mod tests;
mod worker;

use worker::{Phase, Worker};

struct Clip {
    session: u64,
    path: PathBuf,
}

#[derive(Clone)]
struct Intent {
    clip: Arc<Clip>,
    tick: u32,
    params: SourceParams,
    running: bool,
}

#[derive(Default)]
pub(in crate::editor) struct Controller {
    worker: Option<Worker>,
    clip: Option<Arc<Clip>>,
    last: Option<(u32, bool, bool)>,
    setup_error: Option<Arc<str>>,
    muted: bool,
    suspended: bool,
    has_cues: bool,
}

impl Controller {
    pub(super) fn begin(&mut self, project: &Project, audio: &SceneAudio, session: u64) {
        let Some(path) = project.audio_path(audio.asset()) else {
            self.setup_error = Some(format!("Missing audio asset {}", audio.asset()).into());
            return;
        };
        if self.worker().is_none() {
            return;
        }
        self.clip = Some(Arc::new(Clip {
            session,
            path: path.to_owned(),
        }));
    }

    fn worker(&mut self) -> Option<&Worker> {
        if self.worker.is_none() {
            match Worker::spawn(Mode::DefaultDevice) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    self.setup_error = Some(format!("Start audio worker: {error}").into());
                }
            }
        }
        self.worker.as_ref()
    }

    pub(super) fn collect_cues(&mut self, project: &Project, menu: &mut zeph_ui::menu::Menu) {
        let muted = self.muted;
        let suspended = self.suspended;
        for id in menu.drain_button_sounds() {
            if self.has_cues
                && !suspended
                && let Some(path) = project.button_sound_path(&id)
                && let Some(worker) = self.worker()
            {
                worker.cue(path.to_owned(), muted);
            }
        }
    }

    pub(super) fn sync(&mut self, audio: &SceneAudio, tick: u32, playing: bool) {
        let Some((worker, clip)) = self.worker.as_ref().zip(self.clip.as_ref()) else {
            return;
        };
        let running = playing && !self.suspended;
        let state = (tick, running, self.muted);
        if self.last == Some(state) {
            return;
        }
        self.last = Some(state);
        worker.submit(Some(Intent {
            clip: Arc::clone(clip),
            tick,
            params: SourceParams {
                position: audio.position(tick_time(tick).as_secs_f32()),
                gain: if self.muted { 0.0 } else { audio.gain() },
            },
            running,
        }));
    }

    pub(super) fn clear(&mut self) {
        if let Some(worker) = &self.worker {
            worker.submit(None);
        }
        self.clip = None;
        self.new_scene(false);
    }

    pub(super) fn new_scene(&mut self, has_cues: bool) {
        if self.clip.take().is_some()
            && let Some(worker) = &self.worker
        {
            worker.retire_stream();
        }
        self.has_cues = has_cues;
        self.last = None;
        self.setup_error = None;
    }

    pub(super) fn pending(&self) -> bool {
        self.worker.as_ref().is_some_and(Worker::pending)
    }

    fn error(&self) -> Option<Arc<str>> {
        if let Some(error) = &self.setup_error {
            return Some(Arc::clone(error));
        }
        let (report, _) = self.worker.as_ref()?.report();
        if self.has_cues && report.cue_error.is_some() {
            return report.cue_error;
        }
        Arc::ptr_eq(self.clip.as_ref()?, report.clip.as_ref()?)
            .then_some(report.error)
            .flatten()
    }

    fn inspect(&self, audio: Option<&SceneAudio>, native: bool, play_active: bool) -> Value {
        let (report, pending) = self.worker.as_ref().map(Worker::report).unwrap_or_default();
        let current = self
            .clip
            .as_ref()
            .zip(report.clip.as_ref())
            .is_some_and(|(clip, ready)| Arc::ptr_eq(clip, ready));
        let running = self.last.is_some_and(|(_, running, _)| running);
        let target = if running {
            Phase::Playing
        } else {
            Phase::Paused
        };
        let state = if self.setup_error.is_some() || current && report.phase == Phase::Failed {
            "failed"
        } else if current && report.phase == target {
            if pending {
                "updating"
            } else {
                report.phase.name()
            }
        } else if self.clip.is_some() {
            if running { "starting" } else { "pausing" }
        } else if pending {
            "stopping"
        } else if audio.is_some() && !native {
            "headless"
        } else if self.has_cues {
            "button_sounds"
        } else if play_active {
            "silent"
        } else {
            "idle"
        };
        let params = current.then_some(report.params).flatten();
        json!({
            "state": state,
            "pending": pending,
            "muted": self.muted,
            "asset": audio.map(SceneAudio::asset),
            "backend": report.backend.as_deref().filter(|_| current || self.has_cues),
            "tick": report.tick.filter(|_| current),
            "position": params.map(|params| params.position),
            "gain": params.map(|params| params.gain),
            "device_frames": if current || self.has_cues { report.device_frames } else { 0 },
            "mixed_frames": if current || self.has_cues { report.mixed_frames } else { 0 },
            "realtime_allocation_attempts": if current || self.has_cues { report.allocations } else { 0 },
            "button_cues": report.button_cues,
            "button_sound_active": report.button_active,
            "button_sound_error": report.cue_error.as_deref().filter(|_| self.has_cues),
            "error": self.setup_error.as_deref().or_else(|| report.error.as_deref().filter(|_| current)),
        })
    }
}

impl Editor {
    fn active_play_audio(&self) -> Option<&SceneAudio> {
        let session = self.play.session.as_ref()?;
        self.session.project().scenes[session.scene].audio()
    }

    pub(in crate::editor) fn inspect_play_audio(&self) -> Value {
        self.play.audio.inspect(
            self.active_play_audio(),
            self.render_state.is_some(),
            self.play.active(),
        )
    }

    pub(in crate::editor) fn play_audio_muted(&self) -> bool {
        self.play.audio.muted
    }

    pub(in crate::editor) fn set_play_audio_muted(&mut self, muted: bool) {
        self.play.audio.muted = muted;
        if let Some(worker) = &self.play.audio.worker {
            worker.mute(muted);
        }
        self.sync_play_audio();
    }

    pub(in crate::editor) fn suspend_play_audio(&mut self, suspended: bool) {
        if self.play.audio.suspended != suspended {
            self.play.audio.suspended = suspended;
            self.sync_play_audio();
        }
    }

    pub(super) fn sync_play_audio(&mut self) {
        if let Some(session) = self.play.session.as_ref()
            && let Some(audio) = self.session.project().scenes[session.scene].audio()
        {
            let playing = !session.paused
                && !session
                    .renderer
                    .menu()
                    .is_some_and(zeph_ui::menu::Menu::is_paused);
            self.play.audio.sync(audio, session.tick, playing);
        }
    }

    pub(in crate::editor) fn play_audio_toolbar(&mut self, ui: &mut eframe::egui::Ui) {
        if self.active_play_audio().is_none() && !self.play.audio.has_cues {
            return;
        }
        let label = if self.play_audio_muted() {
            "Unmute"
        } else {
            "Mute"
        };
        self.tool_action(ui, super::super::actions::PLAY_MUTE_AUDIO, Some(label));
        if let Some(error) = self.play.audio.error() {
            ui.weak("Audio unavailable").on_hover_text(error.as_ref());
        }
    }
}
