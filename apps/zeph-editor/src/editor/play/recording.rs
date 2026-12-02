use std::path::Path;

use anyhow::{Context, Result};
use eframe::egui;
use serde_json::{Value, json};
use zeph_render::action_replay::{Recorder, Recording, RuntimeInput};

use super::{Command, Session};
use crate::editor::{Editor, document::install_copy};

pub(super) struct Capture {
    recorder: Recorder,
    pub(super) error: Option<String>,
}

impl Capture {
    pub(super) fn new(recorder: Recorder) -> Self {
        Self {
            recorder,
            error: None,
        }
    }

    fn add(&mut self, write: impl FnOnce(&mut Recorder) -> Result<()>) {
        if self.error.is_none()
            && let Err(error) = write(&mut self.recorder)
        {
            self.error = Some(error.to_string());
        }
    }
}

impl Session {
    pub(super) fn collect_menu_input(&mut self) {
        if let Some((capture, menu)) = self.recording.as_mut().zip(self.renderer.menu_mut()) {
            for input in menu.drain_recorded_input() {
                capture.add(|recorder| {
                    recorder.live_event(RuntimeInput::Menu {
                        input,
                        viewport: None,
                    })
                });
            }
        }
    }

    pub(super) fn record_step(&mut self, frame: zeph_input::InputFrame) {
        if let Some(capture) = &mut self.recording {
            let scene = &self.renderer;
            capture.add(|recorder| recorder.live_scene_step(frame, scene));
        }
    }

    pub(super) fn record_event(&mut self, input: RuntimeInput) {
        self.collect_menu_input();
        if let Some(capture) = &mut self.recording {
            capture.add(|recorder| recorder.live_event(input));
        }
    }
}

impl Editor {
    pub(super) fn finish_recording(&mut self, mut session: Session) {
        session.collect_menu_input();
        if let Some(capture) = session.recording.take() {
            if let Some(error) = capture.error {
                self.error = Some(error);
            } else {
                self.play.last_recording = Some(capture.recorder.finish());
                self.status = format!("Recorded {} Play ticks", session.tick);
            }
        }
    }

    pub(in crate::editor) fn save_play_recording(&mut self, path: &Path) -> Result<Value> {
        let recording = self
            .play
            .last_recording
            .as_ref()
            .context("There is no completed Play recording")?;
        install_copy(path, &recording.encode()?)?;
        self.status = format!("Saved Play recording to {}", path.display());
        self.error = None;
        Ok(summary(recording))
    }

    pub(in crate::editor) fn recording_panel(&mut self, ui: &mut egui::Ui) {
        let session = self.play.session.as_ref();
        let can_record = session.is_none()
            && !self.session.has_active_transaction()
            && self
                .session
                .project()
                .scene_index(Some(&self.selected))
                .is_ok_and(|index| self.session.project().scene_may_support_replay(index));
        if let Some(session) = session.filter(|session| session.recording.is_some()) {
            if let Some(error) = session
                .recording
                .as_ref()
                .and_then(|capture| capture.error.as_ref())
            {
                ui.label(error);
            } else {
                ui.label(format!("Recording, {} ticks", session.tick));
            }
            if ui.button("Stop Play").clicked()
                && let Err(error) = self.change_play(Command::Stop)
            {
                self.error = Some(error.to_string());
            }
        } else if ui
            .add_enabled(can_record, egui::Button::new("Record Play"))
            .clicked()
            && let Err(error) = self.change_play(Command::StartRecording)
        {
            self.error = Some(error.to_string());
        }
        if let Some(recording) = &self.play.last_recording {
            ui.label(format!(
                "{}, {} recorded ticks",
                recording.scene(),
                recording.ticks
            ));
            ui.text_edit_singleline(&mut self.play.recording_path)
                .on_hover_text("New replay file path");
            if ui.button("Save replay").clicked() {
                let path = std::path::PathBuf::from(&self.play.recording_path);
                if let Err(error) = self.save_play_recording(&path) {
                    self.error = Some(format!("Save replay: {error:#}"));
                }
            }
        }
        ui.separator();
    }
}

pub(super) fn summary(recording: &Recording) -> Value {
    json!({"scene": recording.scene(), "ticks": recording.ticks})
}
