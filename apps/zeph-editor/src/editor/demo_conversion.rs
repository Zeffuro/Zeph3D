use anyhow::Result;
use eframe::egui;
use zeph_render::{
    EntityVisual,
    editing::{DemoConversionPreview, EditCommand},
};

use super::{Editor, Preview, PreviewRestart, actions::CONVERT_DEMO_GEOMETRY, play::Mode};

pub(super) struct Dialog {
    preview: DemoConversionPreview,
    revision: u64,
    error: Option<String>,
}

impl Editor {
    pub(super) fn demo_conversion_preview(&self) -> Option<&DemoConversionPreview> {
        self.demo_conversion.as_ref().map(|dialog| &dialog.preview)
    }

    pub(super) fn can_convert_selected_demo(&self) -> bool {
        let project = self.session.project();
        project
            .scene_index(Some(&self.selected))
            .is_ok_and(|index| project.scenes[index].can_convert_demo_geometry())
    }

    pub(super) fn open_demo_conversion(&mut self) -> Result<()> {
        let tick = self
            .preview
            .as_ref()
            .filter(|_| !matches!(self.restart_preview, Some(PreviewRestart::Reset)))
            .map_or(0, Preview::tick);
        let preview = self.session.preview_demo_conversion(&self.selected, tick)?;
        self.demo_conversion = Some(Dialog {
            preview,
            revision: self.session.revision(),
            error: None,
        });
        Ok(())
    }

    pub(super) fn show_demo_conversion(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut dialog) = self.demo_conversion.take() else {
            return false;
        };
        let preview = &dialog.preview;
        let current = preview.scene == self.selected
            && self.session.revision() == dialog.revision
            && self.play.mode() == Mode::Editing
            && !self.session.has_active_transaction();
        let modal = egui::Modal::new(egui::Id::new("convert-demo-geometry")).show(ctx, |ui| {
            ui.set_width(390.0);
            ui.heading("Convert Demo Geometry");
            ui.label(format!(
                "Create editable entities from the pose at tick {}.",
                preview.tick
            ));
            if preview.spin_radians_per_second != 0.0 {
                ui.label("This freezes the demo's procedural spin at the shown pose.");
            }
            egui::Grid::new("converted-entities").show(ui, |ui| {
                for entity in &preview.entities {
                    ui.label(&entity.name).on_hover_text(format!(
                        "{}\nTranslation {:?}\nRotation {:?}°\nScale {:?}",
                        entity.id,
                        entity.transform.translation,
                        entity.transform.rotation_degrees,
                        entity.transform.scale,
                    ));
                    let visual = match &entity.visual {
                        None => "Group",
                        Some(EntityVisual::Cube) => "Cube",
                        Some(EntityVisual::Mesh { asset, .. }) => asset.as_str(),
                        Some(EntityVisual::Sprite { texture, .. }) => texture.as_str(),
                        Some(EntityVisual::Skinned { .. }) => {
                            unreachable!("demo conversion uses static meshes")
                        }
                    };
                    ui.label(visual);
                    ui.label(entity.parent.as_deref().unwrap_or("Root"));
                    ui.end_row();
                }
            });
            if !current {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "The scene changed. Open a new preview to convert it.",
                );
            }
            if let Some(error) = &dialog.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                (
                    ui.add_enabled(current, egui::Button::new("Convert"))
                        .clicked(),
                    ui.button("Cancel").clicked(),
                )
            })
            .inner
        });
        let (convert, cancel) = modal.inner;
        if cancel || modal.should_close() {
            return true;
        }
        if convert {
            let edit = EditCommand::ConvertDemoGeometry {
                scene: preview.scene.clone(),
                tick: preview.tick,
            };
            match self.invoke_action(CONVERT_DEMO_GEOMETRY, Some(edit)) {
                Ok(()) => return true,
                Err(error) => dialog.error = Some(format!("{error:#}")),
            }
        }
        self.demo_conversion = Some(dialog);
        true
    }
}
