use std::time::Instant;

use anyhow::{Context, Result};
use eframe::egui;
use zeph_render::{
    Entity, EntityTransform, EntityVisual, SpriteFacing, ViewportProjection, editing::EditCommand,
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

#[derive(Clone, Copy)]
struct PlacementPoint {
    position: [f32; 3],
    on_ground: bool,
}

struct PlacedEntity {
    id: String,
    name: String,
}

pub(super) struct ModelPlacementNotice {
    message: String,
    until: Instant,
}

impl Editor {
    pub(in crate::editor) fn can_place_asset(&self) -> bool {
        self.transform_tools_enabled() && !self.has_gesture()
    }

    fn model_placement_disabled(&self) -> Option<&'static str> {
        if self.document.is_none() {
            return Some("Open a project to place a model.");
        }
        if self.play.active() {
            return Some("Stop Play to place a model.");
        }
        if self.has_gesture() || self.session.has_active_transaction() {
            return Some("Finish the current edit before placing a model.");
        }
        (!self.can_place_asset()).then_some("Open an editable entity scene to place a model.")
    }

    pub(in crate::editor) fn sprite_placement_disabled(&self) -> Option<&'static str> {
        let Some(scene) = self
            .camera_scene()
            .filter(|scene| scene.entities().is_some())
        else {
            return Some("Open an authored entity scene to add a Sprite.");
        };
        if self.document.is_none() {
            return Some("Open a project to place an asset.");
        }
        if self.play.active() {
            return Some("Stop Play to add a Sprite.");
        }
        if !self.can_place_asset() {
            return Some(
                "Finish the current edit or leave the active editor tool to add a Sprite.",
            );
        }
        if !scene.supports_entity_sprites() {
            return Some(
                "This scene uses source mesh coordinates, which require indexed geometry.",
            );
        }
        None
    }

    pub(in crate::editor) fn place_asset_at_view(&mut self, asset: &DraggedAsset) -> Result<()> {
        let target = self
            .editor_camera()
            .map_or([0.0; 3], |camera| camera.target());
        self.place_asset(asset, target, false).map(|_| ())
    }

    fn asset_placement_disabled(&self, asset: &DraggedAsset) -> Option<&'static str> {
        if !self
            .document
            .as_ref()
            .is_some_and(|document| document.root() == asset.project_root)
        {
            return Some("Choose an asset from this project.");
        }
        match asset.kind {
            BrowserKind::Texture => self.sprite_placement_disabled(),
            BrowserKind::Mesh | BrowserKind::Animation => self.model_placement_disabled(),
            _ => Some("Choose a cooked mesh, animation or texture."),
        }
    }

    fn sprite_uses_xy_plane(&self, kind: BrowserKind) -> bool {
        kind == BrowserKind::Texture
            && self
                .camera_scene()
                .is_some_and(zeph_render::Scene::supports_physics_2d)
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
        if self.asset_placement_disabled(&asset).is_some() {
            self.viewport_tools.asset_placement.clear();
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
        if !released && asset.kind != BrowserKind::Texture {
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
        let placement = pointer.and_then(|pointer| {
            if self.sprite_uses_xy_plane(asset.kind) {
                self.xy_sprite_drop_position(response.rect, pointer)
            } else {
                self.asset_drop_position(response.rect, pointer)
            }
        });
        let result = if released {
            placement
                .context("No placement point under the cursor")
                .and_then(|(point, _)| self.place_asset(&asset, point.position, point.on_ground))
                .map(|_| ())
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
                translation: translation.position,
                ..Default::default()
            },
        })?;
        Ok(true)
    }

    fn place_asset(
        &mut self,
        asset: &DraggedAsset,
        mut translation: [f32; 3],
        on_ground: bool,
    ) -> Result<PlacedEntity> {
        if let Some(reason) = self.asset_placement_disabled(asset) {
            anyhow::bail!("{reason}");
        }
        if self.sprite_uses_xy_plane(asset.kind) {
            translation[2] = 0.0;
        }
        let scene =
            scene_entities(&self.session, &self.selected).context("No editable entity scene")?;
        let label = asset_label(asset);
        let id = available_id(label, "asset", |id| {
            scene.entities.iter().any(|entity| entity.id == id)
        });
        let scene = self.selected.clone();
        let entity = Entity {
            id,
            name: label.replace(['-', '_'], " "),
            parent: None,
            transform: EntityTransform {
                translation,
                ..Default::default()
            },
            visual: Some(visual(asset)),
            components: Default::default(),
        };
        let placed = PlacedEntity {
            id: entity.id.clone(),
            name: entity.name.clone(),
        };
        self.apply_edit(if on_ground && asset.kind == BrowserKind::Mesh {
            EditCommand::PlaceMeshOnGround { scene, entity }
        } else {
            EditCommand::CreateEntity { scene, entity }
        })?;
        Ok(placed)
    }

    fn xy_sprite_drop_position(
        &self,
        rect: egui::Rect,
        pointer: egui::Pos2,
    ) -> Option<(PlacementPoint, ViewportProjection)> {
        render_pixel(rect, pointer)?;
        let projection = self.preview.as_ref()?.authored_pick_frame()?.view();
        let position =
            gizmo::View::new(rect, projection.clip_from_world()).xy_plane_hit(pointer)?;
        projection.project(position)?;
        Some((
            PlacementPoint {
                position,
                on_ground: false,
            },
            projection,
        ))
    }

    fn asset_drop_position(
        &mut self,
        rect: egui::Rect,
        pointer: egui::Pos2,
    ) -> Option<(PlacementPoint, ViewportProjection)> {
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
                .map(|position| PlacementPoint {
                    position,
                    on_ground: true,
                })
                .or_else(|| {
                    frame.surface_hit(cursor).map(|position| PlacementPoint {
                        position,
                        on_ground: false,
                    })
                })
                .or_else(|| {
                    view.ground_hit(pointer)
                        .filter(|point| projection.project(*point).is_some())
                        .map(|position| PlacementPoint {
                            position,
                            on_ground: true,
                        })
                })
                .or_else(|| {
                    view.focus_plane_hit(pointer, self.editor_camera()?.target())
                        .map(|position| PlacementPoint {
                            position,
                            on_ground: false,
                        })
                })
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
    match asset.kind {
        BrowserKind::Mesh => EntityVisual::Mesh {
            asset: asset.id.clone(),
            material: None,
        },
        BrowserKind::Animation => EntityVisual::Skinned {
            asset: asset.id.clone(),
            playback: Default::default(),
            markers: Vec::new(),
        },
        BrowserKind::Texture => EntityVisual::Sprite {
            texture: asset.id.clone(),
            size: [1.0; 2],
            facing: SpriteFacing::Fixed,
        },
        _ => unreachable!("asset kind cannot be placed"),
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
