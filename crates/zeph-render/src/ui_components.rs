use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_ui::{Document, WidgetBranch, WidgetId, WidgetInstance};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Library {
    definitions: BTreeMap<String, Source>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    placements: BTreeMap<AssetId, Vec<Placement>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub document: AssetId,
    pub widget: WidgetId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Placement {
    pub name: String,
    pub instance: WidgetInstance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkedUiWidget<'a> {
    pub name: &'a str,
    pub root: WidgetId,
    pub overridden: bool,
}

impl Library {
    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty() && self.placements.is_empty()
    }

    pub fn define(&mut self, name: String, source: Source) -> Result<()> {
        zeph_ui::TextStyle::validate_name(&name).context("Invalid UI component name")?;
        ensure!(
            !self.definitions.contains_key(&name),
            "UI component {name:?} already exists"
        );
        ensure!(
            !self
                .definitions
                .values()
                .any(|existing| existing == &source),
            "This widget is already a UI component source"
        );
        self.definitions.insert(name, source);
        Ok(())
    }

    pub fn source(&self, name: &str) -> Result<&Source> {
        self.definitions
            .get(name)
            .with_context(|| format!("Unknown UI component {name:?}"))
    }

    pub fn definitions(&self) -> impl Iterator<Item = (&str, &Source)> {
        self.definitions
            .iter()
            .map(|(name, source)| (name.as_str(), source))
    }

    pub fn documents(&self) -> impl Iterator<Item = &AssetId> {
        self.definitions
            .values()
            .map(|source| &source.document)
            .chain(self.placements.keys())
    }

    pub fn remove_source(&mut self, id: &AssetId, widget: WidgetId) -> Result<()> {
        let name = self
            .definitions
            .iter()
            .find(|(_, source)| &source.document == id && source.widget == widget)
            .map(|(name, _)| name)
            .context("Choose a UI component source")?;
        ensure!(
            !self
                .placements
                .values()
                .flatten()
                .any(|placement| &placement.name == name),
            "Make the instances independent before removing this UI component source"
        );
        let name = name.clone();
        self.definitions.remove(&name);
        Ok(())
    }

    pub fn placements(&self, id: &AssetId) -> &[Placement] {
        self.placements.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn placements_mut(&mut self, id: AssetId) -> &mut Vec<Placement> {
        self.placements.entry(id).or_default()
    }

    pub fn remove_empty_placements(&mut self) {
        self.placements
            .retain(|_, placements| !placements.is_empty());
    }

    pub fn branch(&self, source: &Source, document: &Document) -> Result<WidgetBranch> {
        let branch = WidgetBranch::capture(document, source.widget)
            .context("A UI component source must remain in its source document")?;
        let generated: BTreeSet<_> = self
            .placements(&source.document)
            .iter()
            .flat_map(|p| p.instance.members())
            .collect();
        ensure!(
            branch.members().all(|id| !generated.contains(&id)),
            "A UI component source cannot contain another linked component"
        );
        Ok(branch)
    }

    pub fn refresh(&mut self, documents: &mut BTreeMap<AssetId, Document>) -> Result<()> {
        let mut branches = BTreeMap::new();
        let mut roots = BTreeSet::new();
        for (name, source) in &self.definitions {
            zeph_ui::TextStyle::validate_name(name).context("Invalid UI component name")?;
            ensure!(
                roots.insert((&source.document, source.widget)),
                "Duplicate UI component source"
            );
            let document = documents
                .get(&source.document)
                .context("Missing UI component source document")?;
            branches.insert(name, self.branch(source, document)?);
        }
        for (id, placements) in &mut self.placements {
            ensure!(!placements.is_empty(), "Empty UI component placements");
            let document = documents
                .get_mut(id)
                .context("Missing UI component destination document")?;
            let mut occupied = BTreeSet::new();
            let mut order = Vec::with_capacity(placements.len());
            for (index, placement) in placements.iter().enumerate() {
                ensure!(
                    placement
                        .instance
                        .members()
                        .all(|member| occupied.insert(member)),
                    "Overlapping linked UI widget IDs"
                );
                let branch = branches
                    .get(&placement.name)
                    .with_context(|| format!("Unknown UI component {:?}", placement.name))?;
                let root = document
                    .nodes
                    .iter()
                    .find(|node| node.id == placement.instance.root())
                    .context("The linked component root is missing")?;
                ensure!(
                    root.parent.is_none_or(|parent| !placements
                        .iter()
                        .any(|p| p.instance.contains(parent))),
                    "Place the component outside a linked instance"
                );
                let delta =
                    branch.member_count() as isize - placement.instance.members().count() as isize;
                order.push((delta, index));
            }
            order.sort_unstable();
            for (_, index) in order {
                let placement = &mut placements[index];
                let branch = &branches[&placement.name];
                placement
                    .instance
                    .refresh(branch.clone(), document)
                    .with_context(|| format!("Update UI component {:?} in {id}", placement.name))?;
            }
        }
        Ok(())
    }

    pub fn validate(&self, documents: &BTreeMap<AssetId, Document>) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let mut library = self.clone();
        let mut checked = documents.clone();
        library.refresh(&mut checked)?;
        ensure!(
            &library == self
                && checked
                    .iter()
                    .all(|(id, doc)| doc.same_authored_values(&documents[id])),
            "Linked UI components do not match their saved widgets"
        );
        Ok(())
    }
}

impl crate::Project {
    pub fn ui_component_names(&self) -> impl Iterator<Item = &str> {
        self.runtime_ui_components
            .definitions()
            .map(|(name, _)| name)
    }

    pub fn ui_component_roots(&self, id: &AssetId) -> impl Iterator<Item = (WidgetId, &str)> {
        self.runtime_ui_components
            .definitions()
            .filter(move |(_, source)| &source.document == id)
            .map(|(name, source)| (source.widget, name))
            .chain(
                self.runtime_ui_components
                    .placements(id)
                    .iter()
                    .map(|placement| (placement.instance.root(), placement.name.as_str())),
            )
    }

    pub fn ui_component_source(&self, id: &AssetId, widget: WidgetId) -> Option<&str> {
        self.runtime_ui_components
            .definitions()
            .find(|(_, source)| &source.document == id && source.widget == widget)
            .map(|(name, _)| name)
    }

    pub fn linked_ui_component(&self, id: &AssetId, widget: WidgetId) -> Option<(&str, WidgetId)> {
        self.linked_ui_widget(id, widget)
            .map(|link| (link.name, link.root))
    }

    pub fn linked_ui_widget(&self, id: &AssetId, widget: WidgetId) -> Option<LinkedUiWidget<'_>> {
        self.runtime_ui_components
            .placements(id)
            .iter()
            .find_map(|placement| {
                let overridden = placement.instance.member_is_overridden(widget)?;
                Some(LinkedUiWidget {
                    name: &placement.name,
                    root: placement.instance.root(),
                    overridden,
                })
            })
    }
}
