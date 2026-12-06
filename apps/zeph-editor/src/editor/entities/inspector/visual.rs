use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    AnimationMarker, AnimationPlayback, EntityVisual, MaterialLibrary, SpriteFacing,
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

mod animation_machine;
mod external_clips;
mod sprite_animation;
#[cfg(test)]
mod tests;

pub(super) use animation_machine::{MachineStart, machine_start};

#[derive(Clone, Copy, PartialEq, Eq)]
enum AssetList {
    Meshes,
    Animations,
    Textures,
}

pub(super) struct Fields {
    asset: bool,
    material: bool,
    animation: bool,
    external_clips: bool,
    machine: bool,
    searching: bool,
    sprite_size: bool,
    sprite_facing: bool,
    sprite_animation: bool,
}

impl Fields {
    pub(super) fn matching(
        query: &str,
        selection: &SelectionView<'_>,
        assets: &InspectorAssets<'_>,
    ) -> Self {
        let skinned = assets.animation.is_some()
            && matches!(selection.active.visual, Some(EntityVisual::Skinned { .. }));
        let single = selection.entities.len() == 1;
        let sprite = matches!(selection.active.visual, Some(EntityVisual::Sprite { .. }));
        Self {
            asset: matches_filter(query, &["visual", "cube", "mesh", "asset", "skinned"])
                || (assets.textures.is_some()
                    && matches_filter(query, &["visual", "asset", "sprite", "texture"])),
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
            ) && skinned,
            external_clips: single
                && skinned
                && matches_filter(
                    query,
                    &[
                        "external animation clips",
                        "clip source",
                        "add clips",
                        "retarget clip",
                        "joint mapping",
                    ],
                ),
            machine: (skinned || sprite)
                && single
                && (matches_filter(
                    query,
                    &[
                        "visual",
                        "animation state machine",
                        "animation graph",
                        "clip slots",
                        "bindings",
                        "animator",
                        "starting state",
                        "initial state",
                        "clip",
                        "loop",
                        "playback speed",
                        "transition",
                        "condition",
                        "action pressed",
                        "variable equals",
                        "clip finished",
                        "crossfade",
                        "movement speed",
                    ],
                ) || (selection.active.components.has_animation_state_machine()
                    && matches_filter(query, &["animation playback", "animation markers"]))),
            searching: !query.is_empty(),
            sprite_size: matches_filter(query, &["visual", "sprite", "size", "width", "height"])
                && single
                && sprite,
            sprite_facing: single
                && sprite
                && matches_filter(query, &["visual", "sprite", "facing", "billboard"]),
            sprite_animation: sprite
                && single
                && matches_filter(
                    query,
                    &[
                        "visual",
                        "sprite animation",
                        "atlas",
                        "separate images",
                        "image sequence",
                        "png",
                        "frame",
                        "clip",
                        "starting clip",
                        "frames per second",
                        "fps",
                        "cell size",
                        "spacing",
                        "margin",
                    ],
                ),
        }
    }

    pub(super) fn any(&self) -> bool {
        self.asset
            || self.material
            || self.animation
            || self.external_clips
            || self.machine
            || self.sprite_size
            || self.sprite_facing
            || self.sprite_animation
    }
}

#[derive(Default)]
pub(super) struct VisualInspector {
    mesh_picker: AssetPicker,
    animation_picker: AssetPicker,
    texture_picker: AssetPicker,
    list: Option<AssetList>,
    playback: Draft<AnimationPlayback>,
    markers: Draft<Vec<AnimationMarker>>,
    machine: animation_machine::Inspector,
    external_clips: external_clips::Inspector,
    sprite_size: Option<([f32; 2], [f32; 2])>,
    sprite_animation: sprite_animation::Inspector,
}

impl VisualInspector {
    pub(super) fn discard_animation_machine_draft(&mut self) {
        self.machine = Default::default();
    }

    pub(super) fn clear_edit(&mut self) {
        self.external_clips = Default::default();
        self.playback = Draft::default();
        self.markers = Draft::default();
        self.discard_animation_machine_draft();
        self.sprite_size = None;
        self.sprite_animation = Default::default();
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        assets: &InspectorAssets<'_>,
        fields: Fields,
        previewing: bool,
    ) -> Option<InspectorEdit> {
        let property = zeph_render::PrefabProperty::Visual;
        let visual_fields = fields.asset
            || fields.material
            || fields.sprite_facing
            || fields.sprite_size
            || fields.animation;
        let (visual, revert) = if fields.asset {
            selection.prefab_row(
                ui,
                "Asset",
                property,
                "Restore the complete visual inherited from the prefab.",
                !previewing,
                |ui, label| self.choose_visual(ui, selection, assets, label),
            )
        } else if visual_fields && selection.origins(&property).row().is_some() {
            selection.prefab_row(
                ui,
                "Visual source",
                property,
                "Restore the complete visual inherited from the prefab.",
                !previewing,
                |_, _| None,
            )
        } else {
            (None, None)
        };
        if let Some(revert) = revert {
            return Some(InspectorEdit::Apply(revert));
        }
        let material = fields
            .material
            .then(|| choose_material(ui, selection, assets.materials))
            .flatten();
        let facing = fields
            .sprite_facing
            .then(|| choose_sprite_facing(ui, selection))
            .flatten();
        let sprite_size = fields
            .sprite_size
            .then(|| self.edit_sprite_size(ui, selection))
            .flatten();
        let sprite_animation = fields
            .sprite_animation
            .then(|| {
                if let Some(revert) = ui
                    .push_id("sprite-animation-source", |ui| {
                        selection.prefab_component_row(
                            ui,
                            zeph_render::components::SPRITE_ANIMATION_ID,
                            !previewing,
                        )
                    })
                    .inner
                {
                    return Some(InspectorEdit::Apply(revert));
                }
                self.sprite_animation
                    .show(ui, selection, assets, fields.searching)
            })
            .flatten();
        let external = fields
            .external_clips
            .then(|| {
                self.external_clips
                    .show(ui, assets, &selection.active.visual, fields.searching)
            })
            .flatten();
        let machine = assets
            .animation
            .as_ref()
            .filter(|_| fields.machine)
            .and_then(|assets| {
                if let Some(revert) = ui
                    .push_id("animation-machine-source", |ui| {
                        selection.prefab_component_row(
                            ui,
                            zeph_render::components::ANIMATION_STATE_MACHINE_ID,
                            !previewing,
                        )
                    })
                    .inner
                {
                    return Some(InspectorEdit::Apply(revert));
                }
                self.machine.show(ui, selection, assets, fields.searching)
            });
        let animation = assets
            .animation
            .as_ref()
            .filter(|_| fields.animation)
            .and_then(|assets| self.edit_animation(ui, selection, assets, previewing));
        if let Some(value) = visual {
            return assign_visual(selection, value);
        }
        if let Some(value) = material {
            return Some(InspectorEdit::Apply(
                selection.edit(EntityPropertyEdit::Visual { value: Some(value) }),
            ));
        }
        facing
            .or(sprite_size)
            .or(sprite_animation)
            .or(external)
            .or(machine)
            .or(animation)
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
                    (
                        Some(EntityVisual::Sprite { texture: left, .. }),
                        Some(EntityVisual::Sprite { texture: right, .. }),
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
                Some(EntityVisual::Sprite { texture, .. }) => texture.as_str(),
            }
        };
        let preview = assets.previews.map(|browser| {
            let (asset, kind) = match current.filter(|_| !mixed) {
                Some(EntityVisual::Mesh { asset, .. }) => (Some(asset), Some(BrowserKind::Mesh)),
                Some(EntityVisual::Skinned { asset, .. }) => {
                    (Some(asset), Some(BrowserKind::Animation))
                }
                Some(EntityVisual::Sprite { texture, .. }) => {
                    (Some(texture), Some(BrowserKind::Texture))
                }
                Some(EntityVisual::Cube) => (None, Some(BrowserKind::Mesh)),
                None => (None, None),
            };
            browser.visual_thumbnail(ui, asset, kind)
        });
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
                let mut list = self
                    .list
                    .filter(|list| match list {
                        AssetList::Meshes => true,
                        AssetList::Animations => assets.animation.is_some(),
                        AssetList::Textures => assets.textures.is_some(),
                    })
                    .unwrap_or(match current {
                        Some(EntityVisual::Skinned { .. }) => AssetList::Animations,
                        Some(EntityVisual::Sprite { .. }) => AssetList::Textures,
                        _ => AssetList::Meshes,
                    });
                if assets.animation.is_some() || assets.textures.is_some() {
                    let before = list;
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut list, AssetList::Meshes, "Meshes");
                        if assets.animation.is_some() {
                            ui.selectable_value(&mut list, AssetList::Animations, "Animations");
                        }
                        if assets.textures.is_some() {
                            ui.selectable_value(&mut list, AssetList::Textures, "Textures");
                        }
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
                    AssetList::Textures => {
                        let active = match current {
                            Some(EntityVisual::Sprite { texture, .. }) if !mixed => Some(texture),
                            _ => None,
                        };
                        self.texture_picker
                            .choose(ui, assets.textures?, active, "cooked textures")
                            .map(|texture| EntityVisual::Sprite {
                                texture,
                                size: [1.0; 2],
                                facing: SpriteFacing::Fixed,
                            })
                    }
                };
                visual.map(Some)
            });
        let response = field.response.labelled_by(field_label);
        let response = if let Some(preview) = preview {
            let rect = if preview.contains_pointer() {
                preview.rect
            } else {
                response.rect
            };
            response.union(preview).with_new_rect(rect)
        } else {
            response
        };
        if let Some(drop) =
            AssetPicker::drop_payload_on(ui, &response, assets.project_root, |drop| {
                match drop.kind {
                    BrowserKind::Mesh => assets.meshes.contains(&drop.id),
                    BrowserKind::Animation => assets
                        .animation
                        .as_ref()
                        .is_some_and(|assets| assets.catalog.contains(&drop.id)),
                    BrowserKind::Texture => assets
                        .textures
                        .is_some_and(|textures| textures.binary_search(&drop.id).is_ok()),
                    _ => false,
                }
            })
        {
            let visual = match drop.kind {
                BrowserKind::Mesh => EntityVisual::Mesh {
                    asset: drop.id.clone(),
                    material: None,
                },
                BrowserKind::Texture => EntityVisual::Sprite {
                    texture: drop.id.clone(),
                    size: [1.0; 2],
                    facing: SpriteFacing::Fixed,
                },
                BrowserKind::Animation => EntityVisual::Skinned {
                    asset: drop.id.clone(),
                    playback: AnimationPlayback::default(),
                    markers: Vec::new(),
                },
                _ => unreachable!("only visual assets are accepted"),
            };
            return Some(Some(visual));
        }
        field.inner.flatten()
    }

    fn edit_sprite_size(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
    ) -> Option<InspectorEdit> {
        let Some(EntityVisual::Sprite {
            texture,
            size,
            facing,
        }) = &selection.active.visual
        else {
            return None;
        };
        let (source, draft) = self.sprite_size.get_or_insert((*size, *size));
        if *source != *size {
            (*source, *draft) = (*size, *size);
        }
        for (title, value) in ["Width", "Height"].into_iter().zip(draft.iter_mut()) {
            property_row(ui, title, |ui, label| {
                ui.add(
                    egui::DragValue::new(value)
                        .speed(0.01)
                        .range(f32::from_bits(1)..=1_000_000.0),
                )
                .labelled_by(label);
            });
        }
        ui.add_enabled(*draft != *size, egui::Button::new("Apply size"))
            .clicked()
            .then(|| {
                InspectorEdit::Apply(selection.edit(EntityPropertyEdit::Visual {
                    value: Some(EntityVisual::Sprite {
                        texture: texture.clone(),
                        size: *draft,
                        facing: *facing,
                    }),
                }))
            })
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
        if selection
            .entities
            .iter()
            .any(|entity| entity.components.has_animation_state_machine())
        {
            if selection.entities.len() > 1 {
                ui.weak("Select visuals with direct playback to edit playback or markers.");
            }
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
            ui.weak("Mixed playback values. A playback edit updates all selected entities.");
        }
        let mut preview = *playback;
        let draft = if previewing {
            &mut preview
        } else {
            self.playback
                .value(selection.scene, assets.revision, || *playback)
        };
        let apply_playback = edit_playback(ui, skin, *playback, draft, mixed);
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
                            playback: apply_playback.unwrap_or(*playback),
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

fn choose_sprite_facing(ui: &mut egui::Ui, selection: &SelectionView<'_>) -> Option<InspectorEdit> {
    let Some(EntityVisual::Sprite {
        texture,
        size,
        facing,
    }) = &selection.active.visual
    else {
        return None;
    };
    let modes = [
        (SpriteFacing::Fixed, "Fixed"),
        (SpriteFacing::FaceCamera, "Face camera"),
        (SpriteFacing::FaceCameraUpright, "Face camera upright"),
    ];
    let mut choice = *facing;
    property_row(ui, "Facing", |ui, label| {
        let current = match choice {
            SpriteFacing::Fixed => "Fixed",
            SpriteFacing::FaceCamera => "Face camera",
            SpriteFacing::FaceCameraUpright => "Face camera upright",
        };
        egui::ComboBox::from_id_salt("sprite-facing")
            .selected_text(current)
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                for (value, label) in modes {
                    ui.selectable_value(&mut choice, value, label);
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Upright sprites turn around the world Y axis.");
    });
    (choice != *facing).then(|| {
        InspectorEdit::Apply(selection.edit(EntityPropertyEdit::Visual {
            value: Some(EntityVisual::Sprite {
                texture: texture.clone(),
                size: *size,
                facing: choice,
            }),
        }))
    })
}

fn assign_visual(
    selection: &SelectionView<'_>,
    value: Option<EntityVisual>,
) -> Option<InspectorEdit> {
    if let Some(EntityVisual::Sprite { texture, .. }) = &value {
        return sprite_texture_edit(selection, texture);
    }
    let entities: Vec<_> = selection
        .entities
        .iter()
        .filter(|entity| match (&value, &entity.visual) {
            (
                Some(EntityVisual::Mesh { asset, .. }),
                Some(EntityVisual::Mesh { asset: other, .. }),
            )
            | (
                Some(EntityVisual::Skinned { asset, .. }),
                Some(EntityVisual::Skinned { asset: other, .. }),
            ) => asset != other,
            (target, current) => target != current,
        })
        .map(|entity| entity.id.clone())
        .collect();
    (!entities.is_empty()).then(|| {
        InspectorEdit::Apply(EditCommand::SetEntityProperty {
            scene: selection.scene.to_owned(),
            entities,
            property: EntityPropertyEdit::Visual { value },
        })
    })
}

fn sprite_texture_edit(selection: &SelectionView<'_>, texture: &AssetId) -> Option<InspectorEdit> {
    let mut commands: Vec<_> = selection
        .entities
        .iter()
        .filter_map(|entity| {
            let (size, facing) = match &entity.visual {
                Some(EntityVisual::Sprite {
                    texture: current,
                    size,
                    facing,
                }) => {
                    if current == texture {
                        return None;
                    }
                    (*size, *facing)
                }
                _ => ([1.0; 2], SpriteFacing::Fixed),
            };
            Some(EditCommand::SetEntityProperty {
                scene: selection.scene.to_owned(),
                entities: vec![entity.id.clone()],
                property: EntityPropertyEdit::Visual {
                    value: Some(EntityVisual::Sprite {
                        texture: texture.clone(),
                        size,
                        facing,
                    }),
                },
            })
        })
        .collect();
    if commands.len() <= 1 {
        commands.pop().map(InspectorEdit::Apply)
    } else {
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
