use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;
use zeph_ui::{Document, WidgetInstance};

use super::{RuntimeUiEdit, same_document, validate_dependencies};
use crate::{
    Project,
    editing::changes::Change,
    ui_components::{Library, Placement, Source},
};

#[derive(Debug)]
pub(crate) struct LinkedChange {
    library: Library,
    documents: BTreeMap<AssetId, Document>,
}

impl LinkedChange {
    pub fn capture(project: &Project) -> Self {
        Self {
            library: project.runtime_ui_components.clone(),
            documents: project.runtime_ui_overrides.clone(),
        }
    }

    pub fn swap(&mut self, project: &mut Project) {
        mem::swap(&mut self.library, &mut project.runtime_ui_components);
        mem::swap(&mut self.documents, &mut project.runtime_ui_overrides);
    }

    pub fn document_differs(&self, project: &Project, id: &AssetId) -> bool {
        !same_document(
            self.documents
                .get(id)
                .or_else(|| project.ui_documents.get(id)),
            project.runtime_ui(id),
        )
    }

    pub fn differs(&self, project: &Project) -> bool {
        self.library != project.runtime_ui_components
            || self
                .documents
                .keys()
                .chain(project.runtime_ui_overrides.keys())
                .any(|id| self.document_differs(project, id))
    }

    fn commit(mut self, project: &mut Project) -> Result<Change> {
        self.library.refresh(&mut self.documents)?;
        let mut dependencies = Vec::new();
        for (id, document) in &self.documents {
            if !same_document(Some(document), project.runtime_ui(id)) {
                dependencies.push(validate_dependencies(project, id, document)?);
            }
        }
        for assets in dependencies {
            assets.publish(project);
        }
        self.swap(project);
        Ok(Change::LinkedRuntimeUi(Box::new(self)))
    }
}

pub(super) fn apply(
    project: &mut Project,
    id: AssetId,
    mut document: Document,
    edit: RuntimeUiEdit,
) -> Result<Change> {
    let mut candidate = LinkedChange::capture(project);
    let library = &mut candidate.library;
    match edit {
        RuntimeUiEdit::DefineComponent { name, widget } => {
            let source = Source {
                document: id.clone(),
                widget,
            };
            library.branch(&source, &document)?;
            library.define(name, source)?;
        }
        RuntimeUiEdit::InsertComponent { name, page, parent } => {
            ensure!(
                parent.is_none_or(|widget| !library
                    .placements(&id)
                    .iter()
                    .any(|p| p.instance.contains(widget))),
                "Place the component outside a linked instance"
            );
            let source = library.source(&name)?;
            let source_document = project
                .runtime_ui(&source.document)
                .context("Missing UI component source document")?;
            let branch = library.branch(source, source_document)?;
            let instance = WidgetInstance::insert(branch, &mut document, page, parent)?;
            library
                .placements_mut(id.clone())
                .push(Placement { name, instance });
        }
        RuntimeUiEdit::ResetComponentWidget { widget } => {
            library
                .placements_mut(id.clone())
                .iter_mut()
                .find(|p| p.instance.contains(widget))
                .context("Choose a linked UI widget")?
                .instance
                .clear_override(widget)?;
        }
        RuntimeUiEdit::MakeComponentIndependent { widget } => {
            let placements = library.placements_mut(id.clone());
            let index = placements
                .iter()
                .position(|p| p.instance.contains(widget))
                .context("Choose a linked UI widget")?;
            placements.remove(index);
            library.remove_empty_placements();
        }
        RuntimeUiEdit::RemoveComponentSource { widget } => library.remove_source(&id, widget)?,
        _ => unreachable!(),
    }
    if candidate.library.documents().any(|asset| *asset == id)
        || project
            .authored_runtime_ui_roots()
            .any(|root| *root.document() == id)
    {
        candidate.documents.insert(id, document);
    } else {
        candidate.documents.remove(&id);
    }
    candidate.commit(project)
}

pub(super) fn update(
    project: &mut Project,
    id: AssetId,
    document: Document,
    deleted_style: Option<&str>,
) -> Result<Change> {
    let mut candidate = LinkedChange::capture(project);
    let current = project
        .runtime_ui(&id)
        .context("Missing runtime UI document")?;
    if same_document(Some(&document), Some(current)) {
        return Ok(Change::LinkedRuntimeUi(Box::new(candidate)));
    }
    let placements = candidate.library.placements_mut(id.clone());
    let after: BTreeMap<_, _> = document.nodes.iter().map(|node| (node.id, node)).collect();
    let before: BTreeMap<_, _> = current.nodes.iter().map(|node| (node.id, node)).collect();
    placements.retain(|p| after.contains_key(&p.instance.root()));
    let generated: BTreeSet<_> = placements
        .iter()
        .flat_map(|p| p.instance.members())
        .collect();
    for node in &document.nodes {
        ensure!(
            generated.contains(&node.id)
                || node
                    .parent
                    .is_none_or(|parent| !generated.contains(&parent)),
            "Add the child to the source component or make the instance independent"
        );
    }
    for placement in placements {
        let members: Vec<_> = placement.instance.members().collect();
        for id in members {
            let node = after
                .get(&id)
                .context("Delete the whole linked component or edit its source")?;
            if !before[&id].same_authored_values(node) {
                let mut prior = before[&id].clone();
                if let Some(name) =
                    deleted_style.filter(|name| prior.text_style.as_deref() == Some(*name))
                {
                    prior.unlink_text_style(current.text_styles[name].clone());
                }
                placement.instance.record_override(&prior, node)?;
            }
        }
    }
    candidate.library.remove_empty_placements();
    if !candidate.library.documents().any(|doc| *doc == id)
        && same_document(project.ui_documents.get(&id), Some(&document))
    {
        candidate.documents.remove(&id);
    } else {
        candidate.documents.insert(id, document);
    }
    candidate.commit(project)
}
