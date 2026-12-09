use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    Document, Layer, MAX_NODES, Node, WidgetBranch, WidgetId, widget_branch::available_ids,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetInstance {
    root: WidgetId,
    ids: BTreeMap<WidgetId, WidgetId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    overrides: BTreeMap<WidgetId, Overrides>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Overrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offset: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<Size>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Size {
    Automatic,
    Fixed([f32; 2]),
}

impl WidgetInstance {
    pub fn insert(
        branch: WidgetBranch,
        document: &mut Document,
        page: Layer,
        parent: Option<WidgetId>,
    ) -> Result<Self> {
        branch.validate_structure()?;
        ensure!(
            document.has_layer(page),
            "Unknown UI page {}",
            page.as_str()
        );
        if let Some(parent) = parent {
            let mut target = None;
            document.visit_widgets(|node, layer| {
                if node.id == parent {
                    target = Some((layer, node.kind.is_container()));
                }
            })?;
            ensure!(
                target == Some((page, true)),
                "Choose a container on the destination UI page"
            );
        }
        let mut free = available_ids(document);
        let root = free.next().context("No free UI widget ID")?;
        let mut instance = Self {
            root,
            ids: BTreeMap::from([(branch.root, root)]),
            overrides: BTreeMap::new(),
        };
        let mut draft = document.clone();
        instance.expand(branch, &mut draft, page, parent, &mut free)?;
        draft.validate()?;
        *document = draft;
        Ok(instance)
    }

    pub const fn root(&self) -> WidgetId {
        self.root
    }

    pub fn members(&self) -> impl Iterator<Item = WidgetId> + '_ {
        self.ids.values().copied()
    }

    pub fn contains(&self, id: WidgetId) -> bool {
        self.members().any(|member| member == id)
    }

    pub fn member_is_overridden(&self, widget: WidgetId) -> Option<bool> {
        self.source_id(widget)
            .map(|source| self.overrides.contains_key(&source))
    }

    pub fn refresh(&mut self, branch: WidgetBranch, document: &mut Document) -> Result<()> {
        branch.validate_structure()?;
        ensure!(
            self.ids.get(&branch.root) == Some(&self.root),
            "The component source root changed"
        );
        let mut selected = None;
        document.visit_widgets(|node, layer| {
            if node.id == self.root {
                selected = Some((layer, node.parent));
            }
        })?;
        let (page, parent) = selected.context("The linked component root is missing")?;
        let members: BTreeSet<_> = self.members().collect();
        ensure!(
            members.len() == self.ids.len()
                && members
                    .iter()
                    .all(|id| document.nodes.iter().any(|node| node.id == *id))
                && self.overrides.keys().all(|id| self.ids.contains_key(id)),
            "Invalid linked component member IDs"
        );
        let insertion = document
            .nodes
            .iter()
            .take_while(|node| node.id != self.root)
            .filter(|node| !members.contains(&node.id))
            .count();
        // New members cannot consume an ID that another widget still references in this edit.
        let mut free = available_ids(document);
        let mut draft = document.clone();
        draft.nodes.retain(|node| !members.contains(&node.id));
        let start = draft.nodes.len();
        let mut instance = self.clone();
        instance.expand(branch, &mut draft, page, parent, &mut free)?;
        let count = draft.nodes.len() - start;
        draft.nodes[insertion..].rotate_right(count);
        draft.validate()?;
        *document = draft;
        *self = instance;
        Ok(())
    }

    pub fn record_override(&mut self, before: &Node, after: &Node) -> Result<()> {
        let id = self
            .source_id(before.id)
            .context("Unknown linked component widget")?;
        let mut supported = before.clone();
        supported.text.clone_from(&after.text);
        supported.layout.offset = after.layout.offset;
        supported.layout.size = after.layout.size;
        ensure!(
            supported.same_authored_values(after),
            "Edit this property on the source component"
        );
        let mut value = self.overrides.get(&id).cloned().unwrap_or_default();
        if before.text != after.text {
            value.text = Some(after.text.clone());
        }
        if before.layout.offset.map(f32::to_bits) != after.layout.offset.map(f32::to_bits) {
            value.offset = Some(after.layout.offset);
        }
        if before.layout.size.map(|v| v.map(f32::to_bits))
            != after.layout.size.map(|v| v.map(f32::to_bits))
        {
            value.size = Some(after.layout.size.map_or(Size::Automatic, Size::Fixed));
        }
        if value != Overrides::default() {
            self.overrides.insert(id, value);
        }
        Ok(())
    }

    pub fn clear_override(&mut self, widget: WidgetId) -> Result<()> {
        let id = self
            .source_id(widget)
            .context("Unknown linked component widget")?;
        self.overrides.remove(&id);
        Ok(())
    }

    fn source_id(&self, widget: WidgetId) -> Option<WidgetId> {
        self.ids
            .iter()
            .find_map(|(&source, &id)| (id == widget).then_some(source))
    }

    fn expand(
        &mut self,
        mut branch: WidgetBranch,
        document: &mut Document,
        page: Layer,
        parent: Option<WidgetId>,
        mut free: impl Iterator<Item = WidgetId>,
    ) -> Result<()> {
        ensure!(
            document.nodes.len() + branch.nodes.len() <= MAX_NODES,
            "The linked component would exceed the UI widget limit"
        );
        let active: BTreeSet<_> = branch.nodes.iter().map(|node| node.id).collect();
        ensure!(
            self.overrides.keys().all(|id| active.contains(id)),
            "The source edit removes a widget with local overrides. Reset those overrides or make the affected instance independent first"
        );
        self.ids.retain(|id, _| active.contains(id));
        for node in &mut branch.nodes {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.ids.entry(node.id) {
                entry.insert(free.next().context("No free UI widget ID")?);
            }
            if let Some(value) = self.overrides.get(&node.id) {
                if let Some(text) = &value.text {
                    node.text.clone_from(text);
                }
                if let Some(offset) = value.offset {
                    node.layout.offset = offset;
                }
                if let Some(size) = value.size {
                    node.layout.size = match size {
                        Size::Automatic => None,
                        Size::Fixed(size) => Some(size),
                    };
                }
            }
        }
        branch.populate(document, page, parent, &self.ids)
    }
}
