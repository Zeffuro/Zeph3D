use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use zeph_render::{Entity, EntityEditorState, EntityScene};

#[derive(Clone, Default)]
pub(super) struct Tree {
    nodes: Vec<Node>,
    indices: HashMap<String, usize>,
    order: Vec<Row>,
    rows: Vec<Row>,
    positions: Vec<Option<usize>>,
    matches: Vec<bool>,
    filter: String,
    filter_names_only: bool,
    pub(super) drag_scope: Arc<()>,
    #[cfg(test)]
    row_rebuilds: usize,
}

#[derive(Clone)]
struct Node {
    id: String,
    name: String,
    search_name: String,
    parent: Option<usize>,
    collapsed: bool,
    children: Vec<usize>,
    start: usize,
    end: usize,
    editor_state: EntityEditorState,
    inherited_hidden: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Row {
    pub node: usize,
    pub depth: usize,
}

impl Tree {
    pub fn refresh(&mut self, scene: &EntityScene) {
        if self.nodes.len() == scene.entities.len()
            && self
                .nodes
                .iter()
                .zip(&scene.entities)
                .all(|(node, entity)| {
                    node.id == entity.id
                        && node.name == entity.name
                        && node.parent.map(|parent| self.id(parent)) == entity.parent.as_deref()
                })
        {
            self.refresh_editor_state(scene);
            return;
        }

        self.drag_scope = Arc::default();
        let mut indices = std::mem::take(&mut self.indices);
        indices.clear();
        indices.extend(
            scene
                .entities
                .iter()
                .enumerate()
                .map(|(index, entity)| (entity.id.clone(), index)),
        );
        self.replace_nodes(
            false,
            scene.entities.iter().map(|entity| {
                let parent = entity
                    .parent
                    .as_deref()
                    .and_then(|id| indices.get(id).copied());
                (entity.id.as_str(), entity.name.as_str(), parent)
            }),
        );
        self.indices = indices;
        self.refresh_editor_state(scene);
    }

    pub fn replace_nodes<'a>(
        &mut self,
        names_only: bool,
        nodes: impl IntoIterator<Item = (&'a str, &'a str, Option<usize>)>,
    ) {
        self.filter_names_only = names_only;
        let collapsed: HashSet<_> = self
            .nodes
            .iter_mut()
            .filter(|node| node.collapsed)
            .map(|node| std::mem::take(&mut node.id))
            .collect();
        self.nodes.clear();
        self.nodes
            .extend(nodes.into_iter().map(|(id, name, parent)| Node {
                id: id.to_owned(),
                name: name.to_owned(),
                search_name: name.to_lowercase(),
                parent,
                collapsed: collapsed.contains(id),
                children: Vec::new(),
                start: 0,
                end: 0,
                editor_state: EntityEditorState::default(),
                inherited_hidden: false,
            }));

        let mut stack = Vec::new();
        for node in 0..self.nodes.len() {
            if let Some(parent) = self.nodes[node].parent {
                self.nodes[parent].children.push(node);
            } else {
                stack.push(Row { node, depth: 0 });
            }
        }
        stack.reverse();
        self.order.clear();
        while let Some(row) = stack.pop() {
            let node = &mut self.nodes[row.node];
            node.start = self.order.len();
            node.end = node.start + 1;
            self.order.push(row);
            stack.extend(node.children.iter().rev().map(|&node| Row {
                node,
                depth: row.depth + 1,
            }));
        }
        for row in self.order.iter().rev() {
            if self.nodes[row.node].children.is_empty() {
                self.nodes[row.node].collapsed = false;
            }
            if let Some(parent) = self.nodes[row.node].parent {
                self.nodes[parent].end = self.nodes[parent].end.max(self.nodes[row.node].end);
            }
        }
        self.rebuild_rows();
    }

    fn refresh_editor_state(&mut self, scene: &EntityScene) {
        for row in &self.order {
            let node = &self.nodes[row.node];
            let inherited_hidden = node.parent.is_some_and(|parent| self.is_hidden(parent));
            let node = &mut self.nodes[row.node];
            node.editor_state = scene.editor_state(&node.id);
            node.inherited_hidden = inherited_hidden;
        }
    }

    pub fn rebuild_rows(&mut self) {
        #[cfg(test)]
        {
            self.row_rebuilds += 1;
        }

        self.rows.clear();
        self.positions.clear();
        self.positions.resize(self.nodes.len(), None);
        let filter = self.filter.trim().to_lowercase();
        if !filter.is_empty() {
            self.matches.clear();
            self.matches.resize(self.nodes.len(), false);
            for row in self.order.iter().rev() {
                let node = &self.nodes[row.node];
                if self.matches[row.node]
                    || node.search_name.contains(&filter)
                    || (!self.filter_names_only && node.id.contains(&filter))
                {
                    self.matches[row.node] = true;
                    if let Some(parent) = node.parent {
                        self.matches[parent] = true;
                    }
                }
            }
        }
        let mut position = 0;
        while let Some(&row) = self.order.get(position) {
            let node = &self.nodes[row.node];
            if filter.is_empty() || self.matches[row.node] {
                self.positions[row.node] = Some(self.rows.len());
                self.rows.push(row);
            }
            position = if filter.is_empty() && node.collapsed {
                node.end
            } else {
                position + 1
            };
        }
    }

    pub fn first_root(&self) -> Option<&str> {
        self.order
            .iter()
            .find(|row| row.depth == 0 && !self.is_locked(row.node))
            .map(|row| self.id(row.node))
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.nodes.iter().map(|node| node.id.as_str())
    }

    pub fn id(&self, node: usize) -> &str {
        self.nodes[node].id.as_str()
    }

    pub fn name(&self, node: usize) -> &str {
        self.nodes[node].name.as_str()
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.indices.get(id).copied()
    }

    pub fn can_select(&self, id: &str) -> bool {
        self.index(id).is_some_and(|node| !self.is_locked(node))
    }

    pub fn editor_state(&self, node: usize) -> EntityEditorState {
        self.nodes[node].editor_state
    }

    pub fn is_locked(&self, node: usize) -> bool {
        self.editor_state(node).locked
    }

    pub fn inherited_hidden(&self, node: usize) -> bool {
        self.nodes[node].inherited_hidden
    }

    pub fn is_hidden(&self, node: usize) -> bool {
        self.editor_state(node).hidden || self.inherited_hidden(node)
    }

    pub fn entity<'a>(&self, scene: &'a EntityScene, id: &str) -> Option<&'a Entity> {
        scene
            .entities
            .get(self.index(id)?)
            .filter(|row| row.id == id)
    }

    pub fn parent(&self, node: usize) -> Option<usize> {
        self.nodes[node].parent
    }

    pub fn has_children(&self, node: usize) -> bool {
        !self.nodes[node].children.is_empty()
    }

    pub fn descendants(&self, id: &str) -> impl Iterator<Item = usize> {
        self.index(id)
            .into_iter()
            .flat_map(move |node| {
                self.order[self.nodes[node].start + 1..self.nodes[node].end].iter()
            })
            .map(|row| row.node)
    }

    pub fn in_subtree(&self, node: usize, root: usize) -> bool {
        (self.nodes[root].start..self.nodes[root].end).contains(&self.nodes[node].start)
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn row_index(&self, id: &str) -> Option<usize> {
        self.row_position(self.index(id)?)
    }

    pub fn row_position(&self, node: usize) -> Option<usize> {
        self.positions[node]
    }

    pub fn filtered(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    pub fn filter_mut(&mut self) -> &mut String {
        &mut self.filter
    }

    pub fn is_collapsed(&self, node: usize) -> bool {
        self.nodes[node].collapsed
    }

    pub fn toggle(&mut self, node: usize) {
        self.nodes[node].collapsed = !self.nodes[node].collapsed;
        self.rebuild_rows();
    }

    pub fn set_all_collapsed(&mut self, collapsed: bool) {
        let mut changed = false;
        for node in &mut self.nodes {
            if !node.children.is_empty() && node.collapsed != collapsed {
                node.collapsed = collapsed;
                changed = true;
            }
        }
        if changed {
            self.rebuild_rows();
        }
    }

    pub fn reveal(&mut self, id: &str) {
        let Some(mut node) = self.index(id) else {
            return;
        };
        if self.row_index(id).is_some() {
            return;
        }
        self.filter.clear();
        while let Some(parent) = self.parent(node) {
            self.nodes[parent].collapsed = false;
            node = parent;
        }
        self.rebuild_rows();
    }

    #[cfg(test)]
    pub fn row_rebuilds(&self) -> usize {
        self.row_rebuilds
    }
}
