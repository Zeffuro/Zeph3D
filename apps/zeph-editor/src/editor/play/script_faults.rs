use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use eframe::egui;
use serde::Serialize;
use zeph_asset::AssetId;

use super::{Command, Editor, Play, Session};
use crate::editor::profiler::{LogLocation, LogTarget, Profiler};

const MAX_DETAILS: usize = 32;

#[cfg(feature = "wasm")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::editor) struct RestartPoint {
    instance: u64,
    tick: u32,
    revision: u64,
}

#[derive(Default)]
pub(super) struct Faults {
    seen: HashMap<&'static str, HashMap<String, u32>>,
    total: usize,
    entries: Vec<Diagnostic>,
}

#[derive(Serialize)]
pub(super) struct Diagnostic {
    scene: String,
    entity: String,
    source: Option<AssetId>,
    language: &'static str,
    observed_tick: u32,
    message: String,
}

impl Diagnostic {
    fn show_message(&self, ui: &mut egui::Ui) {
        if self.language == "Luau"
            && let Some((message, trace)) = self.message.split_once(r"\nstack traceback:\n")
        {
            ui.label(message);
            ui.collapsing("Stack trace", |ui| {
                for frame in trace.split(r"\n") {
                    ui.monospace(frame.trim_start_matches(r"\t"));
                }
            });
        } else if self.language == "Rust"
            && self.message.contains(r"wasm backtrace:\n")
            && let Some((_, cause)) = self.message.rsplit_once(">: ")
        {
            ui.label(cause);
            ui.collapsing("Stack trace", |ui| {
                for frame in self.message.split(r"\n") {
                    ui.monospace(frame.trim_start());
                }
            });
        } else {
            ui.label(&self.message);
        }
    }
}

impl Faults {
    pub(super) fn count(&self) -> usize {
        self.total
    }

    pub(super) fn entries(&self) -> &[Diagnostic] {
        &self.entries
    }

    fn first_report(&mut self, language: &'static str, entity: &str, tick: u32) -> bool {
        let active = self.seen.entry(language).or_default();
        if let Some(last) = active.get_mut(entity) {
            *last = tick;
            return false;
        }
        active.insert(entity.to_owned(), tick);
        self.total += 1;
        true
    }
}

impl Play {
    pub(in crate::editor) fn has_script_faults(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| !s.script_faults.entries.is_empty())
    }
}

impl Session {
    pub(super) fn note_script_faults(
        &mut self,
        project: &zeph_render::Project,
        profiler: &mut Profiler,
    ) {
        let scene = &project.scenes[self.scene];
        let luau = self
            .renderer
            .entity_script_fault_details()
            .chain(self.renderer.retired_entity_script_fault_details())
            .map(|report| ("Luau", report));
        let wasm = self
            .renderer
            .entity_wasm_fault_details()
            .chain(self.renderer.retired_entity_wasm_fault_details())
            .map(|report| ("Rust", report));
        for (language, (entity, fault, asset)) in luau.chain(wasm) {
            if !self.script_faults.first_report(language, entity, self.tick) {
                continue;
            }
            let script = asset.and_then(|id| AssetId::parse(id).ok());
            if self.script_faults.entries.len() < MAX_DETAILS {
                self.script_faults.entries.push(Diagnostic {
                    scene: scene.id.clone(),
                    entity: entity.to_owned(),
                    source: script.clone(),
                    language,
                    observed_tick: self.tick,
                    message: fault.to_owned(),
                });
            }
            let location = scene
                .entities()
                .and_then(|entities| {
                    entities
                        .entities
                        .iter()
                        .find(|candidate| candidate.id == entity)
                })
                .map(|_| {
                    LogTarget::Entity(LogLocation {
                        scene: scene.id.clone(),
                        entity: entity.to_owned(),
                    })
                });
            let source = script
                .as_ref()
                .map_or_else(String::new, |id| format!(" ({id})"));
            profiler.note_linked_error(
                &format!(
                    "{language} Script on {entity:?}{source} at tick {}: {fault}",
                    self.tick
                ),
                location.into_iter().chain(script.map(LogTarget::Script)),
            );
        }
        for active in self.script_faults.seen.values_mut() {
            active.retain(|_, tick| *tick == self.tick);
        }
    }
}

impl Editor {
    #[cfg(feature = "wasm")]
    pub(in crate::editor) fn rust_restart_point(&self, asset: &AssetId) -> Result<RestartPoint> {
        if let Some(reason) = self.script_restart_blocker() {
            bail!("{reason}");
        }
        let session = self.play.session.as_ref().context("Start Play first")?;
        if !session.paused {
            bail!("Pause Play before rebuilding a script.");
        }
        if !session
            .script_faults
            .entries()
            .iter()
            .any(|entry| entry.language == "Rust" && entry.source.as_ref() == Some(asset))
        {
            bail!("{asset} did not report this Rust error.");
        }
        Ok(RestartPoint {
            instance: session.instance,
            tick: session.tick,
            revision: self.session.revision(),
        })
    }

    #[cfg(feature = "wasm")]
    pub(in crate::editor) fn prepare_rust_restart(
        &self,
        asset: &AssetId,
        point: RestartPoint,
        bytes: &[u8],
    ) -> Result<Session> {
        if point != self.rust_restart_point(asset)? {
            bail!("Play or the project changed during the build. Rebuild to try again.");
        }
        let prior = self.play.session.as_ref().context("Start Play first")?;
        let project = self.session.project();
        let renderer =
            zeph_render::SceneRenderer::with_wasm_candidate(project, prior.scene, asset, bytes)?;
        let mut next = Session::from_renderer(project, prior.scene, prior.ui_test, renderer)?;
        next.allow_scene_actions()?;
        Ok(next)
    }

    fn script_restart_blocker(&self) -> Option<String> {
        let Some(play) = &self.play.session else {
            return Some("Start Play first.".into());
        };
        if play.recording.is_some() {
            return Some("Stop recording before restarting Play.".into());
        }
        if play.position_dialog.is_some() || self.session.has_active_transaction() {
            return Some("Finish or cancel the pending edit first.".into());
        }
        if !self.play.has_script_faults() {
            return Some("No script errors in this Play session.".into());
        }
        if let Some(id) = self.script_editor.dirty_game_script() {
            return Some(format!("Save or discard edits to {id} first."));
        }
        #[cfg(feature = "wasm")]
        if self.rust_build_running() {
            return Some("Wait for the Rust build to finish.".into());
        }
        None
    }

    pub(super) fn restart_scripts(&mut self) -> Result<()> {
        if let Some(reason) = self.script_restart_blocker() {
            bail!("{reason}");
        }
        let prior = self.play.session.as_ref().context("Start Play first")?;
        let project = self.session.project();
        let mut next = Session::new(project, prior.scene, prior.ui_test)
            .context("Could not restart the scene. The current Play session is still open")?;
        next.allow_scene_actions()?;
        self.finish_script_restart(next);
        self.status = "Restarted the scene with saved Luau and built Rust scripts".into();
        Ok(())
    }

    pub(in crate::editor) fn finish_script_restart(&mut self, mut next: Session) {
        let prior = self
            .play
            .session
            .as_mut()
            .expect("replacement for active Play");
        next.paused = prior.paused;
        next.view_focus = std::mem::take(&mut prior.view_focus);
        self.install_play_session(next);
    }

    pub(in crate::editor) fn script_restart_button(&mut self, ui: &mut egui::Ui) -> bool {
        let reason = self.script_restart_blocker();
        let restart = ui.add_enabled(reason.is_none(), egui::Button::new("Restart Play"));
        let hint = reason
            .as_deref()
            .unwrap_or("Resets to tick 0 with saved Luau and the last Rust build.");
        ui.add(egui::Label::new(hint).wrap());
        if restart.on_hover_text(hint).clicked() {
            if let Err(error) = self.change_play(Command::RestartScripts) {
                self.error = Some(format!("{error:#}"));
            }
            return true;
        }
        false
    }

    pub(in crate::editor) fn play_script_errors(&mut self, ui: &mut egui::Ui) {
        if !self.play.has_script_faults() {
            return;
        }
        let count = self.play.session.as_ref().unwrap().script_faults.count();
        let title = egui::RichText::new(format!("Script errors ({count})"))
            .color(ui.visuals().warn_fg_color);
        ui.menu_button(title, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            ui.set_width((ui.ctx().content_rect().width() - 48.0).clamp(140.0, 340.0));
            ui.strong("Script errors during Play");
            let mut open = None;
            #[cfg(feature = "wasm")]
            let mut rebuild = None;
            #[cfg(feature = "wasm")]
            let mut diagnostic = None;
            let faults = &self.play.session.as_ref().unwrap().script_faults;
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    #[cfg(feature = "wasm")]
                    let mut shown = std::collections::HashSet::new();
                    for (index, fault) in faults.entries().iter().enumerate() {
                        ui.separator();
                        ui.strong(format!(
                            "{} on {} · tick {}",
                            fault.language, fault.entity, fault.observed_tick
                        ));
                        ui.push_id(index, |ui| fault.show_message(ui));
                        if let Some(id) = &fault.source {
                            if ui.link(format!("Open {id}")).clicked() {
                                open = Some(id.clone());
                            }
                            #[cfg(feature = "wasm")]
                            if fault.language == "Rust"
                                && shown.insert(id)
                                && self.rebuild_script_button(ui, id, &mut diagnostic)
                            {
                                rebuild = Some(id.clone());
                            }
                        }
                    }
                    if count > MAX_DETAILS {
                        ui.weak("Showing the first 32. See Console for more.");
                    }
                });
            ui.separator();
            #[cfg(feature = "wasm")]
            if let Some((asset, location)) = diagnostic {
                ui.close();
                self.open_rust_build_location(&asset, location);
                ui.ctx().request_repaint();
                return;
            }
            #[cfg(feature = "wasm")]
            if let Some(asset) = rebuild {
                ui.close();
                if let Err(error) = self.rebuild_faulted_script(&asset) {
                    self.rust_build_error(&asset, error);
                }
                ui.ctx().request_repaint();
                return;
            }
            ui.label("Restarting discards runtime changes in this scene.");
            if self.script_restart_button(ui) {
                ui.close();
            }
            if let Some(id) = open {
                ui.close();
                if let Err(error) = self.script_editor.open(&self.assets, id) {
                    self.error = Some(format!("{error:#}"));
                }
            }
        });
        #[cfg(feature = "wasm")]
        if self.project_rust.rebuilding_play() {
            ui.spinner();
            ui.label("Rebuilding Rust…");
        }
    }
}
