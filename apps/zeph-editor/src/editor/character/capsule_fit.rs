use std::time::Duration;

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::{
    EntityScene, Project,
    components::{CHARACTER_MOTOR_3D_ID, ComponentValue},
    editing::{EditCommand, EntityPropertyEdit},
};

use crate::{
    editor::{Editor, PreviewRestart, entities::InspectorMode, scene_entities},
    preview::tick_time,
};

pub(in crate::editor) const LABEL: &str = "Fit Capsule to Visual";

pub(in crate::editor) fn choose_visual<'a>(
    ui: &mut egui::Ui,
    scene: &'a EntityScene,
    actor: &str,
) -> Option<&'a str> {
    let response = ui.button(LABEL).on_hover_text(
        "Set the capsule height and feet offset from a model on this actor or its children. The capsule stays centered on the actor.",
    );
    let popup_id = egui::Popup::default_response_id(&response);
    if !response.enabled() {
        egui::Popup::close_id(ui.ctx(), popup_id);
        return None;
    }
    if !response.clicked() && !egui::Popup::is_id_open(ui.ctx(), popup_id) {
        return None;
    }
    let choices = scene.character_fit_visuals(actor);
    if response.clicked()
        && let Ok(rows) = &choices
        && let [only] = rows.as_slice()
    {
        egui::Popup::close_id(ui.ctx(), popup_id);
        return Some(&only.id);
    }
    let mut selected = None;
    egui::Popup::menu(&response).show(|ui| match choices {
        Ok(rows) if rows.is_empty() => {
            ui.label("Add a cube or model to this actor or one of its children.");
        }
        Ok(rows) => {
            ui.strong("Choose the body visual");
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    for entity in rows {
                        let label = if entity.name.is_empty() {
                            &entity.id
                        } else {
                            &entity.name
                        };
                        if ui
                            .push_id(&entity.id, |ui| {
                                ui.button(label).on_hover_text(&entity.id).clicked()
                            })
                            .inner
                        {
                            selected = Some(entity.id.as_str());
                            ui.close();
                        }
                    }
                });
        }
        Err(error) => {
            ui.label(format!("{error:#}"));
        }
    });
    selected
}

pub(super) struct Dimensions {
    pub feet: f32,
    pub height: f32,
    pub radius: f32,
}

pub(super) fn dimensions(
    project: &Project,
    scene: &str,
    actor: &str,
    visual: &str,
    time: Duration,
    radius: f32,
    skin: f32,
) -> Result<Dimensions> {
    let (feet, height) = project.character_visual_fit_in_branch_at(scene, actor, visual, time)?;
    let radius = radius.min(height * 0.5);
    ensure!(
        radius > skin,
        "The model is too short for the current capsule skin."
    );
    Ok(Dimensions {
        feet,
        height,
        radius,
    })
}

impl Editor {
    pub(super) fn capsule_fit_dimensions(
        &self,
        actor: &str,
        visual: &str,
        radius: f32,
        skin: f32,
    ) -> Result<Dimensions> {
        let tick = self
            .preview
            .as_ref()
            .filter(|_| !matches!(self.restart_preview, Some(PreviewRestart::Reset)))
            .map_or(0, |preview| preview.tick());
        dimensions(
            self.session.project(),
            &self.selected,
            actor,
            visual,
            tick_time(tick),
            radius,
            skin,
        )
    }

    pub(in crate::editor) fn fit_motor_capsule(
        &mut self,
        actor: String,
        visual: &str,
    ) -> Result<()> {
        ensure!(
            !self.play.active() && self.inspector_mode() == InspectorMode::Idle,
            "Stop Play and finish the active edit before fitting the capsule."
        );
        let settings = scene_entities(&self.session, &self.selected)
            .and_then(|scene| scene.entities.iter().find(|entity| entity.id == actor))
            .and_then(|entity| entity.components.character_motor_3d())
            .context("The selected actor needs a Character Motor 3D.")?;
        let fit = self.capsule_fit_dimensions(
            &actor,
            visual,
            settings.motor.radius,
            settings.motor.skin,
        )?;
        let fields: zeph_render::components::ComponentFieldEdits = [
            ("feet_offset", settings.feet_offset, fit.feet),
            ("height", settings.motor.height, fit.height),
            ("radius", settings.motor.radius, fit.radius),
        ]
        .into_iter()
        .filter(|(_, current, fitted)| current != fitted)
        .map(|(key, _, value)| (key.to_owned(), Some(ComponentValue::Number(value))))
        .collect();
        if fields.is_empty() {
            return Ok(());
        }
        self.execute(EditCommand::SetEntityProperty {
            scene: self.selected.clone(),
            entities: vec![actor],
            property: EntityPropertyEdit::ComponentFields {
                component: CHARACTER_MOTOR_3D_ID.into(),
                fields,
            },
        });
        Ok(())
    }
}
