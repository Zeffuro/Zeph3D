use std::collections::HashMap;

use eframe::egui;
use zeph_render::editing::{EditCommand, EntityPropertyEdit, EntityTransformField};
use zeph_render::{Entity, EntityScene, EntityTransform};

mod browser;
mod creation;
pub(super) use creation::Availability as PresetAvailability;
pub(super) use creation::Preset;
mod inspector;
mod selection;
#[cfg(test)]
mod tests;
mod tree;

pub(in crate::editor) use browser::DraggedEntity;
pub(in crate::editor) use browser::SpawnedHierarchy;
pub(super) use browser::{HierarchyAction, HierarchyOptions};
pub(super) use browser::{
    hierarchy_disclosure, hierarchy_indent, hierarchy_row_height, hierarchy_row_menu,
    hierarchy_scroll_offset, selectable_hierarchy_row,
};
pub(super) use inspector::{
    AnimationAssets, InspectorAssets, RigidBody3dTarget, ScriptDetails, StateMachine,
    StateMachineTarget,
};
use selection::Selection;
use tree::Tree;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InspectorMode {
    Idle,
    ExternalPreview,
    DragPreview,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Keep frequent inspector edits inline through the immediate UI path"
)]
pub(super) enum InspectorEdit {
    Apply(EditCommand),
    ApplyVisuals(Vec<EditCommand>),
    BindClips(String),
    RetargetClip {
        source: zeph_asset::AssetId,
        recipe: zeph_asset::RetargetClipRecipe,
    },
    FitMotorCapsule {
        actor: String,
        visual: String,
    },
    CreateScript {
        name: String,
    },
    CreateRustScript {
        name: String,
        create: bool,
    },
    EditScript(zeph_asset::AssetId),
    OpenScript(zeph_asset::AssetId),
    Drag {
        update: DragUpdate,
        released: bool,
    },
}

pub(super) enum DragUpdate {
    Unchanged,
    Restore,
    Preview(EntityPropertyEdit),
}

#[derive(Default)]
pub(super) struct EntityEditor {
    scene_id: Option<String>,
    loaded: bool,
    selection: HashMap<String, Selection>,
    tree: Tree,
    reveal: Option<String>,
    draft: Option<Draft>,
    rename: Option<browser::InlineRename>,
    hierarchy_drag: Option<browser::RowDrag>,
    hierarchy_focus: Option<egui::Id>,
    creation_catalog: creation::Catalog,
    inspector: inspector::Inspector,
    next_id: u64,
    #[cfg(test)]
    rows_drawn: std::ops::Range<usize>,
}

struct Draft {
    id: String,
    name: String,
    transform: EntityTransform,
    source_name: String,
    source_transform: EntityTransform,
    mixed_name: bool,
    selection: Vec<String>,
}

impl Draft {
    fn new(entity: &Entity, selection: Vec<String>, mixed_name: bool) -> Self {
        Self {
            id: entity.id.clone(),
            name: if mixed_name {
                String::new()
            } else {
                entity.name.clone()
            },
            transform: entity.transform,
            source_name: entity.name.clone(),
            source_transform: entity.transform,
            mixed_name,
            selection,
        }
    }
}

impl EntityEditor {
    pub(super) fn play_view(&self, scene: &EntityScene) -> Self {
        let mut view = Self {
            scene_id: self.scene_id.clone(),
            loaded: self.loaded,
            tree: self.tree.clone(),
            ..Self::default()
        };
        if let Some((id, selection)) = self.scene_id.as_ref().zip(self.active_selection()) {
            view.selection.insert(id.clone(), selection.clone());
        }
        view.sync_draft(scene);
        view
    }

    pub fn cancel_inspector_drag(&mut self) {
        self.inspector.cancel_drag();
    }

    pub fn clear_hierarchy_focus(&mut self) {
        self.hierarchy_focus = None;
    }

    pub fn clear_selection(&mut self) {
        if let Some(selection) = self.active_selection_mut() {
            selection.replace(None);
        }
        self.draft = None;
        self.rename = None;
        self.inspector.clear_edit();
        self.reveal = None;
    }

    pub fn selected(&self) -> Option<&str> {
        self.active_selection()?.active()
    }

    pub(super) fn selectable_triggers<'a>(&self, scene: &'a EntityScene) -> Vec<&'a Entity> {
        scene
            .character
            .iter()
            .flat_map(|character| &character.colliders)
            .filter(|collider| collider.trigger && self.tree.can_select(&collider.entity))
            .filter_map(|collider| self.tree.entity(scene, &collider.entity))
            .chain(scene.entities.iter().filter(|entity| {
                entity.components.box_trigger_3d().is_some() && self.tree.can_select(&entity.id)
            }))
            .collect()
    }

    pub fn selected_entity<'a>(&self, scene: &'a EntityScene) -> Option<&'a Entity> {
        self.tree.entity(scene, self.selected()?)
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.tree
            .index(id)
            .is_some_and(|node| self.tree.is_hidden(node))
    }

    pub fn selection_count(&self) -> usize {
        self.active_selection().map_or(0, Selection::len)
    }

    pub fn selected_ids(&self) -> impl Iterator<Item = &str> {
        let selection = self.active_selection();
        let single = selection
            .filter(|selection| selection.len() == 1)
            .and_then(Selection::active)
            .filter(|id| self.tree.index(id).is_some());
        let multiple = selection.filter(|selection| selection.len() > 1);
        single.into_iter().chain(
            multiple
                .into_iter()
                .flat_map(|selection| self.tree.ids().filter(move |id| selection.contains(id))),
        )
    }

    #[cfg(test)]
    pub(super) fn scale_fixture(count: usize) -> (Self, EntityScene) {
        const WORKSHOP_SIZE: usize = 100;
        const WORKSTATION_SIZE: usize = 11;

        let id = |index| format!("scale-entity-{index:06}");
        let entities = (0..count)
            .map(|index| {
                let workshop = index / WORKSHOP_SIZE;
                let offset = index % WORKSHOP_SIZE;
                let root = index - offset;
                let (name, parent) = if offset == 0 {
                    (format!("Workshop {workshop}"), None)
                } else {
                    let branch = root + 1 + ((offset - 1) / WORKSTATION_SIZE) * WORKSTATION_SIZE;
                    if branch == index {
                        (format!("Workstation {index}"), Some(id(root)))
                    } else if offset == WORKSHOP_SIZE - 1 && workshop % 25 == 24 {
                        (format!("inspection-marker {index}"), Some(id(branch)))
                    } else {
                        (format!("Component {index}"), Some(id(branch)))
                    }
                };
                Entity {
                    id: id(index),
                    name,
                    parent,
                    transform: EntityTransform::default(),
                    visual: None,
                    components: Default::default(),
                }
            })
            .collect();
        let scene = EntityScene::new(entities);
        let mut editor = Self::default();
        editor.refresh("scale-hierarchy", Some(&scene), None);
        (editor, scene)
    }

    #[cfg(test)]
    pub(super) fn scale_stats(&self) -> (usize, usize, usize) {
        (
            self.tree.rows().len(),
            self.rows_drawn.len(),
            self.tree.row_rebuilds(),
        )
    }

    pub fn set_filter(&mut self, filter: String) {
        let current = self.tree.filter_mut();
        if *current != filter {
            *current = filter;
            self.tree.rebuild_rows();
        }
    }

    pub fn set_expanded(&mut self, id: &str, expanded: bool) -> bool {
        let Some(node) = self
            .tree
            .index(id)
            .filter(|&node| self.tree.has_children(node))
        else {
            return false;
        };
        if self.tree.is_collapsed(node) == expanded {
            self.tree.toggle(node);
        }
        true
    }

    pub fn refresh(
        &mut self,
        scene_id: &str,
        scene: Option<&EntityScene>,
        preferred: Option<&str>,
    ) {
        if self.scene_id.as_deref() != Some(scene_id) {
            self.scene_id = Some(scene_id.to_owned());
            self.tree = Tree::default();
            self.draft = None;
            self.rename = None;
            self.hierarchy_drag = None;
            self.hierarchy_focus = None;
            self.inspector.clear_edit();
            self.reveal = None;
        }
        self.loaded = scene.is_some();
        let Some(scene) = scene else {
            self.tree = Tree::default();
            self.clear_selection();
            return;
        };
        self.tree.refresh(scene);
        if self
            .rename
            .as_ref()
            .is_some_and(|rename| !rename.matches(&self.tree))
        {
            self.rename = None;
        }
        if self
            .reveal
            .as_deref()
            .is_some_and(|id| !self.tree.can_select(id))
        {
            self.reveal = None;
        }
        let selection = self
            .selection
            .entry(scene_id.to_owned())
            .or_insert_with(|| {
                let mut selection = Selection::default();
                selection.replace(self.tree.first_root());
                selection
            });
        selection.reconcile(&self.tree);
        if let Some(id) = preferred.filter(|id| self.tree.can_select(id)) {
            selection.replace(Some(id));
            self.reveal_selected();
        }
        self.sync_draft(scene);
    }

    pub fn select_entity(
        &mut self,
        scene_id: &str,
        scene: &EntityScene,
        id: Option<&str>,
        additive: bool,
    ) -> bool {
        if self.scene_id.as_deref() != Some(scene_id) || !self.loaded {
            return false;
        }
        if let Some(id) = id {
            if self.tree.entity(scene, id).is_none()
                || !self.tree.can_select(id)
                || scene.editor_state(id).locked
            {
                return false;
            }
            self.select_row(scene, id, additive, false);
            self.reveal_selected();
        } else {
            self.clear_selection();
        }
        true
    }

    fn active_selection(&self) -> Option<&Selection> {
        self.selection.get(self.scene_id.as_deref()?)
    }

    fn active_selection_mut(&mut self) -> Option<&mut Selection> {
        self.selection.get_mut(self.scene_id.as_deref()?)
    }

    fn ensure_scene(&mut self, scene_id: &str, scene: &EntityScene) {
        if !self.loaded || self.scene_id.as_deref() != Some(scene_id) {
            self.refresh(scene_id, Some(scene), None);
        }
    }

    fn select_row(&mut self, scene: &EntityScene, id: &str, additive: bool, range: bool) {
        if self.tree.can_select(id)
            && self.tree.entity(scene, id).is_some()
            && let Some(selection) = self
                .scene_id
                .as_deref()
                .and_then(|scene_id| self.selection.get_mut(scene_id))
        {
            self.rename = None;
            selection.select(&self.tree, id, additive, range);
            self.sync_draft(scene);
        }
    }

    pub fn reveal_selected(&mut self) {
        let Some(id) = self.selected().map(str::to_owned) else {
            return;
        };
        self.tree.reveal(&id);
        self.reveal = Some(id);
    }

    fn sync_draft(&mut self, scene: &EntityScene) {
        self.inspector.cancel_drag();
        let Some(entity) = self.selected().and_then(|id| self.tree.entity(scene, id)) else {
            self.draft = None;
            self.inspector.clear_edit();
            return;
        };
        let selection: Vec<_> = self.selected_ids().map(str::to_owned).collect();
        let mixed_name = selection.iter().any(|id| {
            self.tree
                .entity(scene, id)
                .is_some_and(|other| other.name != entity.name)
        });
        match self
            .draft
            .as_mut()
            .filter(|draft| draft.id == entity.id && draft.selection == selection)
        {
            Some(draft) => {
                if draft.source_name != entity.name || draft.mixed_name != mixed_name {
                    if mixed_name {
                        draft.name.clear();
                    } else {
                        draft.name.clone_from(&entity.name);
                    }
                    draft.source_name.clone_from(&entity.name);
                    draft.mixed_name = mixed_name;
                }
                for field in EntityTransformField::ALL {
                    let source = field.values(&draft.source_transform);
                    let current = field.values(&entity.transform);
                    let values = field.values_mut(&mut draft.transform);
                    for (axis, (&before, &after)) in source.iter().zip(current).enumerate() {
                        if before.to_bits() != after.to_bits() {
                            values[axis] = after;
                        }
                    }
                }
                draft.source_transform = entity.transform;
            }
            None => {
                self.inspector.clear_edit();
                self.draft = Some(Draft::new(entity, selection, mixed_name));
            }
        }
    }

    pub(super) fn new_entity(
        &mut self,
        parent: Option<String>,
        preset: &creation::Preset,
    ) -> anyhow::Result<Entity> {
        let mut transform = EntityTransform::default();
        if parent.is_some() {
            transform.translation[1] = 1.5;
        }
        loop {
            self.next_id += 1;
            let id = format!("entity-{}", self.next_id);
            if self.tree.index(&id).is_none() {
                let mut entity = Entity {
                    id,
                    name: String::new(),
                    parent,
                    transform,
                    visual: None,
                    components: Default::default(),
                };
                preset.configure(&mut entity)?;
                return Ok(entity);
            }
        }
    }
}
