use anyhow::Result;
use eframe::egui;
use zeph_render::{Entity, EntityTransform, EntityVisual, editing::EditCommand};

use super::{Editor, gizmo, render_pixel, scene_entities};
use crate::editor::{
    assets::{BrowserKind, DraggedAsset},
    scene_tabs::available_id,
    theme,
};

impl Editor {
    pub(super) fn interact_asset_drop(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
    ) -> Result<bool> {
        let Some(asset) = response.dnd_hover_payload::<DraggedAsset>() else {
            return Ok(false);
        };
        if !self.transform_tools_enabled()
            || self.has_gesture()
            || !self
                .document
                .as_ref()
                .is_some_and(|document| document.root() == asset.project_root)
            || !matches!(asset.kind, BrowserKind::Mesh | BrowserKind::Animation)
        {
            return Ok(false);
        }
        ui.painter().rect_stroke(
            response.rect.shrink(1.0),
            0.0,
            egui::Stroke::new(1.5, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
        if response.dnd_release_payload::<DraggedAsset>().is_none() {
            return Ok(true);
        }
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return Ok(true);
        };
        let label = asset.id.as_str().rsplit('/').next().unwrap_or("asset");
        let id = available_id(label, "asset", |id| {
            scene.entities.iter().any(|entity| entity.id == id)
        });
        let translation = ui
            .ctx()
            .pointer_hover_pos()
            .and_then(|pointer| {
                let preview = self.preview.as_ref()?;
                render_pixel(response.rect, pointer)
                    .and_then(|cursor| preview.terrain_hit(cursor))
                    .or_else(|| {
                        let frame = preview.authored_pick_frame()?;
                        gizmo::View::new(response.rect, frame.view().clip_from_world())
                            .ground_hit(pointer)
                    })
            })
            .unwrap_or_default();
        let visual = if asset.kind == BrowserKind::Mesh {
            EntityVisual::Mesh {
                asset: asset.id.clone(),
                material: None,
            }
        } else {
            EntityVisual::Skinned {
                asset: asset.id.clone(),
                playback: Default::default(),
                markers: Vec::new(),
            }
        };
        self.apply_edit(EditCommand::CreateEntity {
            scene: self.selected.clone(),
            entity: Entity {
                id,
                name: label.replace(['-', '_'], " "),
                parent: None,
                transform: EntityTransform {
                    translation,
                    ..Default::default()
                },
                visual: Some(visual),
                components: Default::default(),
            },
        })?;
        Ok(true)
    }
}
