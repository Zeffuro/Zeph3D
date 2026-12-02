use eframe::egui;
use zeph_asset::{AssetId, RuntimeAssetDir};

use super::{AssetBrowser, BrowserKind, DraggedAsset, view::path_label};
use crate::editor::dock_drag;

pub(in crate::editor) enum AssetSceneAction {
    Place(DraggedAsset),
    CreateSkinnedScene,
}

#[derive(Clone, Copy)]
pub(super) enum SceneAction {
    Place,
    PlaceSprite,
    CreateSkinnedScene,
}

pub(super) struct SceneCreation {
    pub editable: bool,
    pub can_place: bool,
    pub sprite_placement_disabled: Option<&'static str>,
    pub requested: Option<(usize, SceneAction)>,
}

impl SceneCreation {
    fn button(&mut self, ui: &mut egui::Ui, row: Option<usize>, action: SceneAction) {
        let (enabled, label, tip, disabled) = match action {
            SceneAction::Place => (
                self.can_place,
                "Add to scene",
                "Place at the editor camera target. Drag into the viewport to choose a position.",
                if row.is_some() {
                    "Open an editable 3D entity scene to place this asset."
                } else {
                    "Select a cooked mesh, animation or texture."
                },
            ),
            SceneAction::PlaceSprite => (
                self.sprite_placement_disabled.is_none(),
                "Add Sprite",
                "Place at the editor camera target. Drag into the viewport to choose a position.",
                self.sprite_placement_disabled
                    .unwrap_or("Select a cooked texture."),
            ),
            SceneAction::CreateSkinnedScene => (
                self.editable,
                "Create skinned scene",
                "Open this animation in a new scene.",
                "Stop Play or finish the active edit.",
            ),
        };
        if ui
            .add_enabled(enabled && row.is_some(), egui::Button::new(label))
            .on_hover_text(tip)
            .on_disabled_hover_text(disabled)
            .clicked()
            && let Some(row) = row
        {
            self.requested = Some((row, action));
        }
    }
}

impl AssetBrowser {
    pub(in crate::editor) fn script_drag_asset(&self, id: &AssetId) -> Option<DraggedAsset> {
        let kind = if id.as_str().starts_with("script/") {
            BrowserKind::Script
        } else if id.as_str().starts_with("plugin/") {
            BrowserKind::Plugin
        } else {
            return None;
        };
        let directory = RuntimeAssetDir::open(&self.root.join("assets")).ok()?;
        directory.require(id).ok()?;
        Some(DraggedAsset {
            id: id.clone(),
            kind,
            project_root: self.root.clone(),
        })
    }

    fn drag_asset(&self, number: usize) -> Option<DraggedAsset> {
        let file = &self.index.files[number];
        Some(DraggedAsset {
            id: file
                .id
                .as_ref()
                .filter(|_| self.index.movable(number))?
                .clone(),
            kind: file.kind,
            project_root: self.root.clone(),
        })
    }

    fn placement_action(&self, number: usize) -> Option<SceneAction> {
        let action = match self.index.files[number].kind {
            BrowserKind::Mesh | BrowserKind::Animation => SceneAction::Place,
            BrowserKind::Texture => SceneAction::PlaceSprite,
            _ => return None,
        };
        self.index.movable(number).then_some(action)
    }

    pub(super) fn placement_button(
        &self,
        ui: &mut egui::Ui,
        number: Option<usize>,
        create: &mut SceneCreation,
    ) {
        if let Some(row) = number
            && let Some(action) = self.placement_action(row)
        {
            create.button(ui, Some(row), action);
        } else {
            create.button(ui, None, SceneAction::Place);
        }
    }

    pub(super) fn scene_buttons(
        &self,
        ui: &mut egui::Ui,
        number: usize,
        create: &mut SceneCreation,
    ) {
        if let Some(action) = self.placement_action(number) {
            create.button(ui, Some(number), action);
        }
        if self.animation_at(number).is_some() {
            create.button(ui, Some(number), SceneAction::CreateSkinnedScene);
        }
    }

    pub(super) fn scene_action(
        &self,
        number: usize,
        action: SceneAction,
    ) -> Option<AssetSceneAction> {
        match action {
            SceneAction::Place | SceneAction::PlaceSprite => {
                self.drag_asset(number).map(AssetSceneAction::Place)
            }
            SceneAction::CreateSkinnedScene => Some(AssetSceneAction::CreateSkinnedScene),
        }
    }

    pub(super) fn asset_sense(&self, number: usize) -> egui::Sense {
        let file = &self.index.files[number];
        if !file.source
            && file.id.is_some()
            && file.error.is_none()
            && self.index.identity_error(number).is_none()
        {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        }
    }

    pub(super) fn asset_response(
        &self,
        response: egui::Response,
        number: usize,
        create: &mut SceneCreation,
    ) -> egui::Response {
        let file = &self.index.files[number];
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(asset) = self.drag_asset(number)
        {
            response.dnd_set_drag_payload(asset);
        }
        let placeable = self.placement_action(number).is_some();
        if placeable {
            dock_drag::register(&response, || {
                dock_drag::Payload::Asset(self.drag_asset(number).expect("valid cooked asset"))
            });
        }
        if placeable || self.animation_at(number).is_some() {
            response.context_menu(|ui| {
                self.scene_buttons(ui, number, create);
                if create.requested.is_some() {
                    ui.close();
                }
            });
        }
        response.on_hover_ui(|ui| {
            ui.set_max_width(ui.spacing().tooltip_width);
            ui.label(path_label(&file.path));
            if let Some(id) = &file.id {
                ui.monospace(id.as_str());
            }
        })
    }
}
