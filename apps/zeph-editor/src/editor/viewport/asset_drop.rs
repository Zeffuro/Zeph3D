use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::{
    Entity, EntityTransform, EntityVisual, ViewportProjection, editing::EditCommand,
};

use super::{Editor, gizmo, render_pixel, scene_entities};
use crate::editor::{
    assets::{BrowserKind, DraggedAsset},
    prefabs::DraggedPrefab,
    scene_tabs::available_id,
    theme,
};

mod external;
mod preview;
#[cfg(test)]
mod tests;

pub(super) use preview::Guide;
use preview::Probe;

impl Editor {
    pub(in crate::editor) fn can_place_asset(&self) -> bool {
        self.transform_tools_enabled() && !self.terrain_tools.enabled && !self.has_gesture()
    }

    pub(in crate::editor) fn place_asset_at_view(&mut self, asset: &DraggedAsset) -> Result<()> {
        let target = self
            .editor_camera()
            .map_or([0.0; 3], |camera| camera.target());
        self.place_asset(asset, target)
    }

    fn can_place_project_asset(&self, asset: &DraggedAsset) -> bool {
        self.can_place_asset()
            && self
                .document
                .as_ref()
                .is_some_and(|document| document.root() == asset.project_root)
            && matches!(asset.kind, BrowserKind::Mesh | BrowserKind::Animation)
    }

    pub(super) fn interact_asset_drop(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
    ) -> Result<bool> {
        let Some(asset) = response.dnd_hover_payload::<DraggedAsset>() else {
            if egui::DragAndDrop::payload::<DraggedAsset>(ui.ctx()).is_none() {
                self.viewport_tools.asset_placement.clear();
            }
            return Ok(false);
        };
        if !self.can_place_project_asset(&asset) {
            return Ok(false);
        }
        let released = response.dnd_release_payload::<DraggedAsset>().is_some();
        let preview = !self.extensions.current().hide_asset_drop_preview;
        if !released && !preview {
            self.viewport_tools.asset_placement.clear();
            return Ok(true);
        }
        let guide = &mut self.viewport_tools.asset_placement;
        guide.activate(&asset, &self.selected);
        if !released {
            let project = self.session.project();
            guide.prepare(ui.ctx(), || {
                project.asset_placement(&self.selected, &visual(&asset))
            });
        }
        let pointer = ui.input(|input| {
            if released {
                input.pointer.interact_pos()
            } else {
                input.pointer.hover_pos()
            }
        });
        let placement =
            pointer.and_then(|pointer| self.asset_drop_position(response.rect, pointer));
        let result = if released {
            placement
                .context("No placement point under the cursor")
                .and_then(|(translation, _)| self.place_asset(&asset, translation))
        } else {
            Ok(())
        };
        // The release frame still paints the old viewport texture.
        if preview
            && result.is_ok()
            && let Some(pointer) = pointer
        {
            if let Some((point, projection)) = placement {
                self.viewport_tools
                    .asset_placement
                    .paint(ui, response.rect, point, projection);
            }
            draw_placement(ui, response.rect, pointer, asset_label(&asset));
        }
        if released {
            self.viewport_tools.asset_placement.clear();
        }
        result.map(|()| true)
    }

    pub(super) fn interact_prefab_drop(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
    ) -> Result<bool> {
        let Some(prefab) = response.dnd_hover_payload::<DraggedPrefab>() else {
            return Ok(false);
        };
        if !self.can_place_asset()
            || !self
                .document
                .as_ref()
                .is_some_and(|doc| doc.root() == prefab.project_root)
            || !self.session.prefabs().contains_key(&prefab.id)
        {
            return Ok(false);
        }
        self.viewport_tools.asset_placement.clear();
        if response.dnd_release_payload::<DraggedPrefab>().is_none() {
            if !self.extensions.current().hide_asset_drop_preview
                && let Some(pointer) = ui.ctx().pointer_hover_pos()
                && self.asset_drop_position(response.rect, pointer).is_some()
            {
                draw_placement(ui, response.rect, pointer, &prefab.id);
            }
            return Ok(true);
        }
        let pointer = ui.input(|input| input.pointer.interact_pos());
        let (translation, _) = pointer
            .and_then(|pointer| self.asset_drop_position(response.rect, pointer))
            .context("No placement point under the cursor")?;
        let scene =
            scene_entities(&self.session, &self.selected).context("No editable 3D entity scene")?;
        let instance = available_id(&prefab.id, "instance", |id| {
            scene.entities.iter().any(|entity| entity.id == id)
        });
        self.apply_edit(EditCommand::InstantiatePrefab {
            scene: self.selected.clone(),
            prefab: prefab.id.clone(),
            instance,
            parent: None,
            transform: EntityTransform {
                translation,
                ..Default::default()
            },
        })?;
        Ok(true)
    }

    fn place_asset(&mut self, asset: &DraggedAsset, translation: [f32; 3]) -> Result<()> {
        ensure!(
            self.can_place_project_asset(asset),
            "Open an editable 3D entity scene in this project"
        );
        let scene =
            scene_entities(&self.session, &self.selected).context("No editable 3D entity scene")?;
        let label = asset_label(asset);
        let id = available_id(label, "asset", |id| {
            scene.entities.iter().any(|entity| entity.id == id)
        });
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
                visual: Some(visual(asset)),
                components: Default::default(),
            },
        })
    }

    fn asset_drop_position(
        &mut self,
        rect: egui::Rect,
        pointer: egui::Pos2,
    ) -> Option<([f32; 3], ViewportProjection)> {
        let preview = self.preview.as_ref()?;
        let cursor = render_pixel(rect, pointer)?;
        let frame = preview.authored_pick_frame()?;
        let projection = frame.view();
        let probe = Probe {
            rect,
            cursor,
            projection,
            revision: self.session.revision(),
            tick: preview.tick(),
        };
        let cached = self.viewport_tools.asset_placement.cached(probe);
        let position = cached.unwrap_or_else(|| {
            let view = gizmo::View::new(rect, projection.clip_from_world());
            preview
                .terrain_hit(cursor)
                .or_else(|| frame.surface_hit(cursor))
                .or_else(|| {
                    view.ground_hit(pointer)
                        .filter(|point| projection.project(*point).is_some())
                })
                .or_else(|| view.focus_plane_hit(pointer, self.editor_camera()?.target()))
        });
        self.viewport_tools
            .asset_placement
            .remember(probe, position);
        Some((position?, projection))
    }
}

fn asset_label(asset: &DraggedAsset) -> &str {
    asset.id.as_str().rsplit('/').next().unwrap_or("asset")
}

fn visual(asset: &DraggedAsset) -> EntityVisual {
    if asset.kind == BrowserKind::Mesh {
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
    }
}

fn draw_placement(ui: &egui::Ui, rect: egui::Rect, pointer: egui::Pos2, label: &str) {
    let painter = ui.painter().with_clip_rect(rect);
    let color = theme::accent(ui);
    painter.circle_filled(pointer, 10.0, ui.visuals().extreme_bg_color);
    let stroke = egui::Stroke::new(2.0, color);
    painter.circle_stroke(pointer, 10.0, stroke);
    for offset in [egui::vec2(4.0, 0.0), egui::vec2(0.0, 4.0)] {
        painter.line_segment([pointer - offset, pointer + offset], stroke);
    }
    let text = painter.layout_no_wrap(
        label.into(),
        egui::TextStyle::Small.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    let padding = egui::vec2(6.0, 3.0);
    let size = text.size() + 2.0 * padding;
    let x = if pointer.x > rect.center().x {
        pointer.x - 16.0 - size.x
    } else {
        pointer.x + 16.0
    };
    let above = pointer.y - 14.0 - size.y;
    let y = if above >= rect.top() {
        above
    } else {
        pointer.y + 14.0
    };
    let min = rect.min + egui::vec2(2.0, 2.0);
    let max = (rect.max - size - egui::vec2(2.0, 2.0)).max(min);
    let label_rect = egui::Rect::from_min_size(egui::pos2(x, y).clamp(min, max), size);
    painter.rect_filled(label_rect, 4.0, ui.visuals().panel_fill);
    painter.galley(label_rect.min + padding, text, ui.visuals().text_color());
}
