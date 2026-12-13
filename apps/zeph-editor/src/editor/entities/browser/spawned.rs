use std::collections::HashMap;

use eframe::egui;
use zeph_render::{EntityId, SceneRenderer};

use super::{hierarchy_disclosure, hierarchy_indent, selectable_hierarchy_row};
use crate::editor::entities::Tree;

#[derive(Default)]
pub(in crate::editor) struct SpawnedHierarchy {
    tree: Tree,
    entries: Vec<SpawnedRow>,
    indices: HashMap<EntityId, usize>,
    revision: u64,
    selected: Option<EntityId>,
}

pub(in crate::editor) struct SpawnedRow {
    pub entity: EntityId,
    pub name: String,
    pub source: String,
    pub instance: u64,
    parent: Option<EntityId>,
    key: String,
    root_label: Option<String>,
}

pub(super) enum RowEvent {
    Select(usize),
    Toggle(usize),
}

impl SpawnedHierarchy {
    pub fn refresh(&mut self, renderer: &SceneRenderer) {
        let revision = renderer.spawned_hierarchy_revision();
        if self.revision == revision {
            return;
        }
        let mut entries = Vec::new();
        renderer.visit_spawned_hierarchy(|row| {
            entries.push(SpawnedRow {
                entity: row.entity,
                parent: row.parent,
                name: row.name.to_owned(),
                source: row.source.to_owned(),
                key: format!("{:?}", row.entity),
                instance: row.instance,
                root_label: row
                    .parent
                    .is_none()
                    .then(|| format!("{} #{}", row.name, row.instance)),
            });
        });
        entries.sort_by_key(|row| row.instance);
        self.indices.clear();
        self.indices.extend(
            entries
                .iter()
                .enumerate()
                .map(|(index, row)| (row.entity, index)),
        );
        self.tree.replace_nodes(
            true,
            entries.iter().map(|row| {
                (
                    row.key.as_str(),
                    row.root_label.as_deref().unwrap_or(&row.name),
                    row.parent.map(|parent| self.indices[&parent]),
                )
            }),
        );
        self.entries = entries;
        self.revision = revision;
        if self.selected().is_none() {
            self.clear_selection();
        }
    }

    pub fn selected(&self) -> Option<&SpawnedRow> {
        self.indices
            .get(&self.selected?)
            .map(|&index| &self.entries[index])
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
    }

    pub(super) fn len(&self) -> usize {
        self.tree.rows().len()
    }

    pub(super) fn has_entries(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(super) fn set_filter(&mut self, filter: &str) {
        let current = self.tree.filter_mut();
        if current != filter {
            filter.clone_into(current);
            self.tree.rebuild_rows();
        }
    }

    pub(super) fn set_all_collapsed(&mut self, collapsed: bool) {
        self.tree.set_all_collapsed(collapsed);
    }

    pub(super) fn active_index(&self) -> Option<usize> {
        self.tree.row_position(*self.indices.get(&self.selected?)?)
    }

    pub(super) fn select(&mut self, index: usize) {
        self.selected = Some(self.entries[self.tree.rows()[index].node].entity);
    }

    pub(super) fn navigate_branch(&mut self, index: usize, expand: bool) -> Option<usize> {
        let row = self.tree.rows()[index];
        if !self.tree.filtered()
            && self.tree.has_children(row.node)
            && self.tree.is_collapsed(row.node) == expand
        {
            self.tree.toggle(row.node);
            return None;
        }
        if expand {
            self.tree
                .rows()
                .get(index + 1)
                .filter(|child| child.depth > row.depth)
                .map(|_| index + 1)
        } else {
            self.tree
                .parent(row.node)
                .and_then(|node| self.tree.row_position(node))
        }
    }

    pub(super) fn show_row(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        height: f32,
    ) -> Option<RowEvent> {
        let row = self.tree.rows()[index];
        let entry = &self.entries[row.node];
        ui.push_id(entry.entity, |ui| {
            ui.horizontal(|ui| {
                hierarchy_indent(ui, row.depth, 0.0);
                let collapsed = (!self.tree.filtered() && self.tree.has_children(row.node))
                    .then(|| self.tree.is_collapsed(row.node));
                let toggle = hierarchy_disclosure(ui, height, collapsed);
                let clicked = selectable_hierarchy_row(
                    ui,
                    height,
                    self.tree.name(row.node),
                    |_, _| None,
                    self.selected == Some(entry.entity),
                    egui::Sense::click(),
                    |ui, center| {
                        ui.painter().circle_stroke(
                            center,
                            3.0,
                            egui::Stroke::new(1.0, ui.visuals().weak_text_color()),
                        );
                    },
                )
                .on_hover_text(&entry.source)
                .clicked();
                if toggle {
                    Some(RowEvent::Toggle(row.node))
                } else {
                    clicked.then_some(RowEvent::Select(index))
                }
            })
            .inner
        })
        .inner
    }

    pub(super) fn toggle(&mut self, node: usize) {
        self.tree.toggle(node);
    }
}
