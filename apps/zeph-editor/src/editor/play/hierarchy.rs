use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::Editor;
use crate::editor::{
    entities::{EntityEditor, HierarchyAction, HierarchyOptions},
    ui_authoring,
    workbench_inspector::{inspector_identity, property_row},
};

#[cfg(test)]
mod tests;

impl Editor {
    pub(in crate::editor) fn prepare_play_hierarchy(&mut self) {
        let Some(play) = self.play.session.as_ref() else {
            return;
        };
        if play.visiting_hierarchy.is_some() || self.play.authored_hierarchy.is_some() {
            return;
        }
        if let Some(scene) = self.session.project().scenes[play.scene].entities() {
            let view = self.entities.play_view(scene);
            self.play.authored_hierarchy =
                Some(Box::new(std::mem::replace(&mut self.entities, view)));
        }
    }

    pub(in crate::editor) fn authored_hierarchy(&self) -> &EntityEditor {
        self.play
            .authored_hierarchy
            .as_deref()
            .unwrap_or(&self.entities)
    }

    pub(in crate::editor) fn select_play_entity(
        &mut self,
        id: Option<&str>,
        additive: bool,
    ) -> Result<()> {
        self.prepare_play_hierarchy();
        let play = self
            .play
            .session
            .as_mut()
            .context("Start Play to inspect a running entity")?;
        let scene = &self.session.project().scenes[play.scene];
        let entities = scene
            .entities()
            .context("This scene has no authored entities")?;
        ensure!(
            id.is_none_or(|id| !entities.editor_state(id).locked),
            "Selection is locked for this entity"
        );
        let hierarchy = play
            .visiting_hierarchy
            .as_deref_mut()
            .unwrap_or(&mut self.entities);
        ensure!(
            hierarchy.select_entity(&scene.id, entities, id, additive),
            "Entity is unavailable in the playing scene"
        );
        Ok(())
    }

    pub(in crate::editor) fn play_hierarchy(&mut self, ui: &mut egui::Ui) {
        self.prepare_play_hierarchy();
        let Some(play) = self.play.session.as_mut() else {
            return;
        };
        let scene = &self.session.project().scenes[play.scene];
        ui.strong(&scene.title).on_hover_text(&scene.id);
        let Some(entities) = scene.entities() else {
            ui.weak("This scene has no authored entities.");
            return;
        };
        let widgets = ui_authoring::hierarchy_widgets(
            &self.session,
            &scene.id,
            self.assets.textures(),
            None,
            play.renderer.menu().map(|menu| menu.ui().layer()),
        );
        let hierarchy = play
            .visiting_hierarchy
            .as_deref_mut()
            .unwrap_or(&mut self.entities);
        let action = hierarchy.browser_with_widgets(
            ui,
            &scene.id,
            entities,
            None,
            widgets,
            HierarchyOptions::default(),
        );
        if matches!(action, Some(HierarchyAction::SelectionChanged)) {
            Self::request_ui_inspector(ui.ctx());
        }
    }

    pub(in crate::editor) fn inspected_hierarchy(&self) -> &EntityEditor {
        self.play
            .session
            .as_ref()
            .and_then(|play| play.visiting_hierarchy.as_deref())
            .unwrap_or(&self.entities)
    }

    pub(in crate::editor) fn play_inspector_header(&self, ui: &mut egui::Ui) {
        let Some(play) = self.play.session.as_ref() else {
            return;
        };
        let scene = &self.session.project().scenes[play.scene];
        let hierarchy = self.inspected_hierarchy();
        let entity = scene
            .entities()
            .and_then(|scene| hierarchy.selected_entity(scene));
        if let Some(entity) = entity {
            let count = hierarchy.selection_count();
            let summary = (count > 1).then(|| format!("{count} entities selected"));
            inspector_identity(
                ui,
                &entity.name,
                &entity.id,
                &entity.id,
                summary.as_deref(),
                false,
            );
            if count == 1 {
                if let Some(body) = play.renderer.rigid_body_3d_snapshot(&entity.id) {
                    for (title, [x, y, z]) in [
                        ("World position", body.position),
                        ("Linear velocity", body.velocity),
                    ] {
                        property_row(ui, title, |ui, label| {
                            ui.label(format!("{x:.2}, {y:.2}, {z:.2}"))
                                .labelled_by(label);
                        });
                    }
                }
                if let Some((state, seconds)) = play.renderer.animation_machine_state(&entity.id) {
                    property_row(ui, "Current state", |ui, label| {
                        ui.label(format!("{state} · {seconds:.2} s"))
                            .labelled_by(label);
                    });
                }
                if let Some((state, ticks)) = play.renderer.behavior_machine_status(&entity.id) {
                    property_row(ui, "Gameplay state", |ui, label| {
                        ui.label(format!("{state} · {ticks} ticks"))
                            .labelled_by(label);
                    });
                }
            }
        } else {
            ui.heading(&scene.title);
        }
        ui.separator();
    }
}
