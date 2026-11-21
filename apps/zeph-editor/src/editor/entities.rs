use std::collections::HashMap;

use eframe::egui::{self, RichText};
use zeph_asset::AssetId;
use zeph_render::editing::EditCommand;
use zeph_render::{Entity, EntityScene, EntityTransform, EntityVisual};

use super::{ACCENT, MUTED};

#[derive(Default)]
pub(super) struct EntityEditor {
    draft: Option<Draft>,
    next_id: u64,
}

struct Draft {
    id: String,
    name: String,
    transform: EntityTransform,
}

impl From<&Entity> for Draft {
    fn from(entity: &Entity) -> Self {
        Self {
            id: entity.id.clone(),
            name: entity.name.clone(),
            transform: entity.transform,
        }
    }
}

impl EntityEditor {
    pub fn clear_selection(&mut self) {
        self.draft = None;
    }

    pub fn refresh(&mut self, scene: Option<&EntityScene>, preferred: Option<&str>) {
        let selected = preferred.or_else(|| self.selected());
        self.draft = scene
            .and_then(|scene| {
                selected
                    .and_then(|id| find_entity(scene, id))
                    .or_else(|| scene.entities.iter().find(|entity| entity.parent.is_none()))
            })
            .map(Draft::from);
    }

    pub fn browser(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
    ) -> Option<EditCommand> {
        let mut children = HashMap::<_, Vec<_>>::new();
        for entity in &scene.entities {
            children
                .entry(entity.parent.as_deref())
                .or_default()
                .push(entity);
        }
        ui.heading("Entities");
        let (add_root, add_child) = ui
            .horizontal(|ui| {
                (
                    ui.button("Add root").clicked(),
                    ui.add_enabled(self.selected().is_some(), egui::Button::new("Add child"))
                        .clicked(),
                )
            })
            .inner;
        if scene.entities.is_empty() {
            ui.label(RichText::new("No entities").color(MUTED));
        } else {
            let selected = self.selected();
            let mut clicked = None;
            egui::ScrollArea::both()
                .id_salt(("entity-tree", scene_id))
                .show(ui, |ui| {
                    show_rows(ui, &children, None, 0, selected, &mut clicked);
                });
            if let Some(entity) = clicked {
                self.draft = Some(Draft::from(entity));
            }
        }
        if add_root || add_child {
            let parent = self.selected().filter(|_| add_child).map(str::to_owned);
            return Some(EditCommand::CreateEntity {
                scene: scene_id.to_owned(),
                entity: self.new_entity(scene, parent),
            });
        }
        None
    }

    pub fn inspector<'a>(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
        mesh_assets: impl Iterator<Item = &'a AssetId>,
    ) -> Option<EditCommand> {
        let draft = self.draft.as_mut()?;
        let entity = find_entity(scene, &draft.id)?;
        ui.push_id((scene_id, &entity.id), |ui| {
            let mut command = None;
            ui.label(RichText::new(&entity.id).monospace().color(ACCENT));
            ui.label("Entity name");
            let name = ui.text_edit_singleline(&mut draft.name);
            let enter = name.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let name_changed = draft.name != entity.name;
            let rename = ui.add_enabled(name_changed, egui::Button::new("Rename"));
            if name_changed && (rename.clicked() || enter) {
                command = Some(EditCommand::RenameEntity {
                    scene: scene_id.to_owned(),
                    entity: entity.id.clone(),
                    name: draft.name.clone(),
                });
            }
            ui.add_space(8.0);
            ui.label("Parent");
            if let Some(parent) = choose_parent(ui, scene, entity) {
                command = Some(EditCommand::ReparentEntity {
                    scene: scene_id.to_owned(),
                    entity: entity.id.clone(),
                    parent,
                });
            }
            ui.label("Visual");
            if let Some(visual) = choose_visual(ui, entity, mesh_assets) {
                command = Some(EditCommand::SetEntityVisual {
                    scene: scene_id.to_owned(),
                    entity: entity.id.clone(),
                    visual,
                });
            }
            ui.add_space(8.0);
            vector(
                ui,
                "Local translation",
                &mut draft.transform.translation,
                0.05,
            );
            vector(
                ui,
                "Local rotation (degrees)",
                &mut draft.transform.rotation_degrees,
                1.0,
            );
            vector(ui, "Local scale", &mut draft.transform.scale, 0.01);
            if ui
                .add_enabled(
                    draft.transform != entity.transform,
                    egui::Button::new("Apply transform"),
                )
                .clicked()
            {
                command = Some(EditCommand::SetEntityTransform {
                    scene: scene_id.to_owned(),
                    entity: entity.id.clone(),
                    transform: draft.transform,
                });
            }
            ui.add_space(8.0);
            let leaf = !scene
                .entities
                .iter()
                .any(|candidate| candidate.parent.as_deref() == Some(entity.id.as_str()));
            if ui
                .add_enabled(leaf, egui::Button::new("Delete entity"))
                .on_disabled_hover_text("Move or delete its children first")
                .clicked()
            {
                command = Some(EditCommand::DeleteEntity {
                    scene: scene_id.to_owned(),
                    entity: entity.id.clone(),
                });
            }
            command
        })
        .inner
    }

    fn selected(&self) -> Option<&str> {
        self.draft.as_ref().map(|draft| draft.id.as_str())
    }

    fn new_entity(&mut self, scene: &EntityScene, parent: Option<String>) -> Entity {
        let mut transform = EntityTransform::default();
        if parent.is_some() {
            transform.translation[1] = 1.5;
        }
        loop {
            self.next_id += 1;
            let id = format!("entity-{}", self.next_id);
            if find_entity(scene, &id).is_none() {
                return Entity {
                    id,
                    name: format!("Cube {}", self.next_id),
                    parent,
                    transform,
                    visual: Some(EntityVisual::Cube),
                };
            }
        }
    }
}

fn find_entity<'a>(scene: &'a EntityScene, id: &str) -> Option<&'a Entity> {
    scene.entities.iter().find(|entity| entity.id == id)
}

fn show_rows<'a>(
    ui: &mut egui::Ui,
    children: &HashMap<Option<&'a str>, Vec<&'a Entity>>,
    parent: Option<&'a str>,
    depth: u32,
    selected: Option<&str>,
    clicked: &mut Option<&'a Entity>,
) {
    let Some(siblings) = children.get(&parent) else {
        return;
    };
    for &entity in siblings {
        let id = entity.id.as_str();
        ui.push_id(id, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(14.0 * depth as f32);
                if ui
                    .add_sized(
                        [ui.available_width().max(76.0), 22.0],
                        egui::Button::new(&entity.name)
                            .truncate()
                            .selected(selected == Some(id)),
                    )
                    .on_hover_ui(|ui| {
                        ui.label(&entity.name);
                        ui.monospace(id);
                    })
                    .clicked()
                    && selected != Some(id)
                {
                    *clicked = Some(entity);
                }
            });
        });
        show_rows(ui, children, Some(id), depth + 1, selected, clicked);
    }
}

fn choose_parent(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    entity: &Entity,
) -> Option<Option<String>> {
    let current = entity.parent.as_deref();
    let current_name = current
        .and_then(|id| find_entity(scene, id))
        .map_or("Root", |parent| &parent.name);
    let mut selected = current;
    egui::ComboBox::from_id_salt("parent")
        .selected_text(current_name)
        .truncate()
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut selected, None, "Root");
            for candidate in &scene.entities {
                if !in_subtree(scene, candidate, &entity.id) {
                    ui.selectable_value(
                        &mut selected,
                        Some(candidate.id.as_str()),
                        &candidate.name,
                    )
                    .on_hover_text(&candidate.id);
                }
            }
        });
    (selected != current).then(|| selected.map(str::to_owned))
}

fn in_subtree<'a>(scene: &'a EntityScene, mut candidate: &'a Entity, root: &str) -> bool {
    loop {
        if candidate.id == root {
            return true;
        }
        let Some(parent) = candidate
            .parent
            .as_deref()
            .and_then(|id| find_entity(scene, id))
        else {
            return false;
        };
        candidate = parent;
    }
}

fn choose_visual<'a>(
    ui: &mut egui::Ui,
    entity: &Entity,
    mesh_assets: impl Iterator<Item = &'a AssetId>,
) -> Option<Option<EntityVisual>> {
    let current = entity.visual.as_ref();
    let label = match current {
        None => "None",
        Some(EntityVisual::Cube) => "Cube",
        Some(EntityVisual::Mesh { asset }) => asset.as_str(),
    };
    egui::ComboBox::from_id_salt("visual")
        .selected_text(label)
        .truncate()
        .show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), "None").clicked() && current.is_some() {
                return Some(None);
            }
            let cube = matches!(current, Some(EntityVisual::Cube));
            if ui.selectable_label(cube, "Cube").clicked() && !cube {
                return Some(Some(EntityVisual::Cube));
            }
            for asset in mesh_assets {
                let active =
                    matches!(current, Some(EntityVisual::Mesh { asset: id }) if id == asset);
                if ui.selectable_label(active, asset.as_str()).clicked() && !active {
                    return Some(Some(EntityVisual::Mesh {
                        asset: asset.clone(),
                    }));
                }
            }
            None
        })
        .inner
        .flatten()
}

fn vector(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3], speed: f64) {
    ui.label(label);
    ui.horizontal(|ui| {
        for (axis, value) in ["X ", "Y ", "Z "].into_iter().zip(values) {
            ui.add(egui::DragValue::new(value).prefix(axis).speed(speed));
        }
    });
}
