use eframe::egui;
use zeph_render::{
    AnimationMarker, AnimationPlayback, EntityVisual, MaterialLibrary,
    editing::{EditCommand, EntityPropertyEdit},
};

use crate::editor::{
    animation::{edit_playback, marker_settings},
    assets::{AssetPicker, BrowserKind},
    lighting::Draft,
};

use super::{
    AnimationAssets, InspectorAssets, InspectorEdit, SelectionView, matches_filter, property_row,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum AssetList {
    Meshes,
    Animations,
}

pub(super) struct Fields {
    asset: bool,
    material: bool,
    animation: bool,
}

impl Fields {
    pub(super) fn matching(
        query: &str,
        selection: &SelectionView<'_>,
        assets: &InspectorAssets<'_>,
    ) -> Self {
        Self {
            asset: matches_filter(query, &["visual", "cube", "mesh", "asset", "skinned"]),
            material: matches_filter(query, &["visual", "material"])
                && !assets.materials.is_empty()
                && matches!(selection.active.visual, Some(EntityVisual::Mesh { .. })),
            animation: matches_filter(
                query,
                &[
                    "visual",
                    "animation playback",
                    "clip",
                    "blend weight",
                    "speed",
                    "loop clips",
                    "animation markers",
                    "particle burst",
                ],
            ) && assets.animation.is_some()
                && matches!(selection.active.visual, Some(EntityVisual::Skinned { .. })),
        }
    }

    pub(super) fn any(&self) -> bool {
        self.asset || self.material || self.animation
    }
}

#[derive(Default)]
pub(super) struct VisualInspector {
    mesh_picker: AssetPicker,
    animation_picker: AssetPicker,
    list: Option<AssetList>,
    playback: Draft<AnimationPlayback>,
    markers: Draft<Vec<AnimationMarker>>,
}

impl VisualInspector {
    pub(super) fn clear_edit(&mut self) {
        self.playback = Draft::default();
        self.markers = Draft::default();
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        assets: &InspectorAssets<'_>,
        fields: Fields,
        previewing: bool,
    ) -> Option<InspectorEdit> {
        let visual = fields
            .asset
            .then(|| {
                property_row(ui, "Asset", |ui, label| {
                    self.choose_visual(ui, selection, assets, label)
                })
            })
            .flatten();
        let material = fields
            .material
            .then(|| choose_material(ui, selection, assets.materials))
            .flatten();
        let animation = assets
            .animation
            .as_ref()
            .filter(|_| fields.animation)
            .and_then(|assets| self.edit_animation(ui, selection, assets, previewing));
        if let Some(value) = visual.or(material.map(Some)) {
            let entities = selection
                .entities
                .iter()
                .filter(|entity| {
                    !matches!(
                        (&value, &entity.visual),
                        (
                            Some(EntityVisual::Skinned { asset, .. }),
                            Some(EntityVisual::Skinned { asset: other, .. }),
                        ) if asset == other
                    )
                })
                .map(|entity| entity.id.clone())
                .collect();
            return Some(InspectorEdit::Apply(EditCommand::SetEntityProperty {
                scene: selection.scene.to_owned(),
                entities,
                property: EntityPropertyEdit::Visual { value },
            }));
        }
        animation
    }

    fn choose_visual(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        assets: &InspectorAssets<'_>,
        field_label: egui::Id,
    ) -> Option<Option<EntityVisual>> {
        let current = selection.active.visual.as_ref();
        let mixed =
            selection
                .entities
                .iter()
                .any(|entity| match (current, entity.visual.as_ref()) {
                    (
                        Some(EntityVisual::Mesh { asset: left, .. }),
                        Some(EntityVisual::Mesh { asset: right, .. }),
                    )
                    | (
                        Some(EntityVisual::Skinned { asset: left, .. }),
                        Some(EntityVisual::Skinned { asset: right, .. }),
                    ) => left != right,
                    (left, right) => left != right,
                });
        let label = if mixed {
            "Mixed values"
        } else {
            match current {
                None => "No visual",
                Some(EntityVisual::Cube) => "Cube",
                Some(EntityVisual::Mesh { asset, .. } | EntityVisual::Skinned { asset, .. }) => {
                    asset.as_str()
                }
            }
        };
        let field = egui::ComboBox::from_id_salt("visual")
            .selected_text(label)
            .width(ui.available_width())
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                let no_visual = !mixed && current.is_none();
                if ui.selectable_label(no_visual, "No visual").clicked() {
                    ui.close();
                    return (!no_visual).then_some(None);
                }
                let cube = !mixed && matches!(current, Some(EntityVisual::Cube));
                if ui.selectable_label(cube, "Cube").clicked() {
                    ui.close();
                    return (!cube).then_some(Some(EntityVisual::Cube));
                }
                let mut list = self.list.unwrap_or(match current {
                    Some(EntityVisual::Skinned { .. }) => AssetList::Animations,
                    _ => AssetList::Meshes,
                });
                if assets.animation.is_some() {
                    let before = list;
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut list, AssetList::Meshes, "Meshes");
                        ui.selectable_value(&mut list, AssetList::Animations, "Animations");
                    });
                    if before != list {
                        self.list = Some(list);
                    }
                }
                let visual = match list {
                    AssetList::Meshes => {
                        let active = match current {
                            Some(EntityVisual::Mesh { asset, .. }) if !mixed => Some(asset),
                            _ => None,
                        };
                        self.mesh_picker
                            .choose(ui, assets.meshes, active, "cooked meshes")
                            .map(|asset| EntityVisual::Mesh {
                                asset,
                                material: None,
                            })
                    }
                    AssetList::Animations => {
                        let active = match current {
                            Some(EntityVisual::Skinned { asset, .. }) if !mixed => Some(asset),
                            _ => None,
                        };
                        let catalog = assets.animation.as_ref()?.catalog;
                        self.animation_picker
                            .choose(ui, catalog, active, "cooked animations")
                            .map(|asset| EntityVisual::Skinned {
                                asset,
                                playback: AnimationPlayback::default(),
                                markers: Vec::new(),
                            })
                    }
                };
                visual.map(Some)
            });
        let response = field.response.labelled_by(field_label);
        if let Some(asset) =
            AssetPicker::drop_on(ui, &response, assets.project_root, |drop| match drop.kind {
                BrowserKind::Mesh => assets.meshes.contains(&drop.id),
                BrowserKind::Animation => assets
                    .animation
                    .as_ref()
                    .is_some_and(|assets| assets.catalog.contains(&drop.id)),
                _ => false,
            })
        {
            if !mixed
                && matches!(
                    current,
                    Some(EntityVisual::Mesh { asset: current, .. } | EntityVisual::Skinned { asset: current, .. }) if *current == asset
                )
            {
                return None;
            }
            let visual = if asset.as_str().starts_with("mesh/") {
                EntityVisual::Mesh {
                    asset,
                    material: None,
                }
            } else {
                EntityVisual::Skinned {
                    asset,
                    playback: AnimationPlayback::default(),
                    markers: Vec::new(),
                }
            };
            return Some(Some(visual));
        }
        field.inner.flatten()
    }

    fn edit_animation(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        assets: &AnimationAssets<'_>,
        previewing: bool,
    ) -> Option<InspectorEdit> {
        let Some(EntityVisual::Skinned {
            asset,
            playback,
            markers,
        }) = &selection.active.visual
        else {
            return None;
        };
        if selection.entities.iter().any(|entity| {
            !matches!(&entity.visual, Some(EntityVisual::Skinned { asset: other, .. }) if other == asset)
        }) {
            return None;
        }
        let skin = assets.project.animation_asset(asset)?;
        let tracks = selection
            .entities
            .iter()
            .filter_map(|entity| match &entity.visual {
                Some(EntityVisual::Skinned {
                    playback, markers, ..
                }) => Some((&entity.id, *playback, markers)),
                _ => None,
            });
        let mixed = tracks.clone().any(|(_, other, _)| other != *playback);
        ui.label("Animation playback");
        if mixed {
            ui.weak("Mixed playback values. Applying replaces playback on all selected entities.");
        }
        let mut preview = *playback;
        let draft = if previewing {
            &mut preview
        } else {
            self.playback
                .value(selection.scene, assets.revision, || *playback)
        };
        edit_playback(ui, skin, draft);
        let apply_playback = ui
            .add_enabled(
                mixed || *draft != *playback,
                egui::Button::new("Apply playback"),
            )
            .clicked()
            .then_some(*draft);
        if selection.entities.len() == 1 {
            let mut preview;
            let draft = if previewing {
                preview = markers.clone();
                &mut preview
            } else {
                self.markers
                    .value(selection.scene, assets.revision, || markers.clone())
            };
            if marker_settings(ui, skin, playback.clip, markers, draft, !previewing) {
                return Some(InspectorEdit::Apply(selection.edit(
                    EntityPropertyEdit::Visual {
                        value: Some(EntityVisual::Skinned {
                            asset: asset.clone(),
                            playback: *playback,
                            markers: draft.clone(),
                        }),
                    },
                )));
            }
        } else {
            ui.weak("Select one entity to edit animation markers.");
        }
        let playback = apply_playback?;
        if tracks.clone().all(|(_, _, other)| other == markers) {
            return Some(InspectorEdit::Apply(selection.edit(
                EntityPropertyEdit::Visual {
                    value: Some(EntityVisual::Skinned {
                        asset: asset.clone(),
                        playback,
                        markers: markers.clone(),
                    }),
                },
            )));
        }
        let commands = tracks
            .filter(|(_, current, _)| *current != playback)
            .map(|(id, _, markers)| EditCommand::SetEntityProperty {
                scene: selection.scene.to_owned(),
                entities: vec![id.clone()],
                property: EntityPropertyEdit::Visual {
                    value: Some(EntityVisual::Skinned {
                        asset: asset.clone(),
                        playback,
                        markers: markers.clone(),
                    }),
                },
            })
            .collect();
        Some(InspectorEdit::ApplyVisuals(commands))
    }
}

fn choose_material(
    ui: &mut egui::Ui,
    selection: &SelectionView<'_>,
    library: &MaterialLibrary,
) -> Option<EntityVisual> {
    let Some(EntityVisual::Mesh { asset, material }) = &selection.active.visual else {
        return None;
    };
    if library.is_empty() || selection.entities.iter().any(|entity| !matches!(&entity.visual, Some(EntityVisual::Mesh { asset: other, .. }) if other == asset)) {
        return None;
    }
    let mixed = selection.is_mixed(|entity| entity.visual.as_ref());
    let name = if mixed {
        "Mixed values"
    } else {
        material.as_deref().unwrap_or("Cooked material")
    };
    let choice = property_row(ui, "Material", |ui, label| {
        let field = egui::ComboBox::from_id_salt("mesh-material")
            .selected_text(name)
            .truncate()
            .show_ui(ui, |ui| {
                let cooked = !mixed && material.is_none();
                if ui.selectable_label(cooked, "Cooked material").clicked() && !cooked {
                    return Some(None);
                }
                for id in library.keys() {
                    let active = !mixed && material.as_ref() == Some(id);
                    if ui.selectable_label(active, id).clicked() && !active {
                        return Some(Some(id.clone()));
                    }
                }
                None
            });
        field.response.labelled_by(label);
        field.inner.flatten()
    })?;
    Some(EntityVisual::Mesh {
        asset: asset.clone(),
        material: choice,
    })
}
