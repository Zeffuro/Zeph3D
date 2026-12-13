use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Serialize;

use super::{Editor, Session};
use crate::editor::PreviewRestart;

#[cfg(test)]
mod tests;

#[derive(Serialize)]
pub(in crate::editor) struct PlayPositions {
    scene: String,
    tick: u32,
    sample: String,
    positions: Vec<PositionChange>,
}

#[derive(Serialize)]
struct PositionChange {
    entity: String,
    name: String,
    before: [f32; 3],
    after: [f32; 3],
}

pub(super) struct PositionDialog {
    changes: PlayPositions,
    selected: HashSet<String>,
    error: Option<String>,
}

impl Editor {
    pub(in crate::editor) fn play_positions_unavailable(&self) -> Option<&'static str> {
        let Some(play) = self.play.session.as_ref() else {
            return Some("Start Play first");
        };
        if !play.paused {
            return Some("Pause Play to review positions");
        }
        if play.ui_test.is_some() {
            return Some("Runtime UI tests have no positions to apply");
        }
        let scene = &self.session.project().scenes[play.scene];
        if scene.id != self.selected {
            return Some("Play is in a different scene from the editor");
        }
        if scene.entities().is_none() {
            return Some("This scene has no authored entities");
        }
        None
    }

    pub(in crate::editor) fn inspect_play_positions(&self) -> Result<PlayPositions> {
        if let Some(reason) = self.play_positions_unavailable() {
            anyhow::bail!("{reason}");
        }
        let play = self.play.session.as_ref().expect("checked play session");
        let scene = &self.session.project().scenes[play.scene];
        let entities = scene.entities().expect("checked authored entities");
        let current: HashMap<_, _> = play.renderer.authored_translations().collect();
        let positions = entities
            .entities
            .iter()
            .filter_map(|entity| {
                if entities.editor_state(&entity.id).locked || self.entities.is_hidden(&entity.id) {
                    return None;
                }
                let before = entity.transform.translation;
                let after = *current.get(entity.id.as_str())?;
                (before != after).then(|| PositionChange {
                    entity: entity.id.clone(),
                    name: entity.name.clone(),
                    before,
                    after,
                })
            })
            .collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&(
            play.instance,
            &scene.id,
            self.session.revision(),
            play.tick,
            &positions,
        ))?;
        Ok(PlayPositions {
            scene: scene.id.clone(),
            tick: play.tick,
            sample: blake3::hash(&bytes).to_hex().to_string(),
            positions,
        })
    }

    pub(in crate::editor) fn apply_play_positions(
        &mut self,
        sample: &str,
        entities: &[String],
    ) -> Result<usize> {
        let changes = self.inspect_play_positions()?;
        ensure!(
            changes.sample == sample,
            "Play positions changed. Review the current positions before applying"
        );
        ensure!(
            !entities.is_empty() && entities.len() <= changes.positions.len(),
            "Choose one or more changed positions"
        );
        let available: HashMap<_, _> = changes
            .positions
            .iter()
            .map(|change| (change.entity.as_str(), change.after))
            .collect();
        let mut selected = HashSet::with_capacity(entities.len());
        let translations = entities
            .iter()
            .map(|id| {
                ensure!(selected.insert(id), "Duplicate entity {id:?}");
                let after = available
                    .get(id.as_str())
                    .with_context(|| format!("No editable changed position for {id:?}"))?;
                Ok((id.as_str(), *after))
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            self.session
                .apply_entity_translations(&changes.scene, &translations)?,
            "The selected positions did not change"
        );
        self.stop_play(false)?;
        self.restart_preview = Some(PreviewRestart::PreserveTick);
        self.refresh_entities(None);
        self.recipe_packages.clear_preview();
        let count = translations.len();
        self.status = format!(
            "Applied {count} Play position{}",
            if count == 1 { "" } else { "s" }
        );
        Ok(count)
    }

    pub(in crate::editor) fn open_play_position_dialog(&mut self) -> Result<()> {
        let changes = self.inspect_play_positions()?;
        let hierarchy = self
            .play
            .authored_observation
            .as_ref()
            .filter(|view| view.visible)
            .map_or(&self.entities, |view| &view.hierarchy);
        let selection: HashSet<_> = hierarchy.selected_ids().collect();
        let selected = changes
            .positions
            .iter()
            .filter(|change| selection.contains(change.entity.as_str()))
            .map(|change| change.entity.clone())
            .collect();
        self.release_game_input();
        self.preview_pending = true;
        self.play
            .session
            .as_mut()
            .expect("checked play session")
            .position_dialog = Some(PositionDialog {
            changes,
            selected,
            error: None,
        });
        Ok(())
    }

    pub(in crate::editor) fn show_play_position_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut dialog) = self
            .play
            .session
            .as_mut()
            .and_then(|play| play.position_dialog.take())
        else {
            return false;
        };
        let result = egui::Modal::new(egui::Id::new("apply-play-positions")).show(ctx, |ui| {
            ui.set_width(408.0);
            ui.heading("Apply Play Positions");
            if dialog.changes.positions.is_empty() {
                ui.label("No editable entity positions changed.");
            } else {
                ui.label("Choose which local positions to keep.");
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for change in &dialog.changes.positions {
                            let mut checked = dialog.selected.contains(&change.entity);
                            if ui
                                .checkbox(&mut checked, &change.name)
                                .on_hover_text(&change.entity)
                                .changed()
                            {
                                if checked {
                                    dialog.selected.insert(change.entity.clone());
                                } else {
                                    dialog.selected.remove(&change.entity);
                                }
                            }
                            let coordinates =
                                |[x, y, z]: [f32; 3]| format!("[{x:.3}, {y:.3}, {z:.3}]");
                            ui.monospace(format!(
                                "{} → {}",
                                coordinates(change.before),
                                coordinates(change.after)
                            ))
                            .on_hover_text(format!("{:?} → {:?}", change.before, change.after));
                        }
                    });
            }
            if let Some(error) = &dialog.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                let apply = ui
                    .add_enabled(
                        !dialog.selected.is_empty(),
                        egui::Button::new("Apply and Stop"),
                    )
                    .clicked();
                let cancel = ui.button("Cancel").clicked();
                (apply, cancel)
            })
            .inner
        });
        let (apply, cancel) = result.inner;
        if cancel || result.should_close() {
            return true;
        }
        if apply {
            let selected: Vec<_> = dialog
                .changes
                .positions
                .iter()
                .filter(|change| dialog.selected.contains(&change.entity))
                .map(|change| change.entity.clone())
                .collect();
            match self.apply_play_positions(&dialog.changes.sample, &selected) {
                Ok(_) => return true,
                Err(error) => dialog.error = Some(format!("{error:#}")),
            }
        }
        if let Some(Session {
            position_dialog, ..
        }) = &mut self.play.session
        {
            *position_dialog = Some(dialog);
        }
        true
    }
}
