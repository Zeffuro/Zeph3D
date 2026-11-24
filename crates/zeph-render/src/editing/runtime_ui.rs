use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, CookedAssetDir};
use zeph_ui::{Document, Layer, LayerConfig, Layout, Navigation, Node, WidgetId};

use super::changes::Change;
use crate::Project;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuntimeUiEdit {
    SetWidget {
        node: Node,
    },
    SetText {
        widget: WidgetId,
        text: String,
    },
    SetLayout {
        widget: WidgetId,
        layout: Layout,
    },
    SetState {
        widget: WidgetId,
        disabled: bool,
        hidden: bool,
    },
    SetNavigation {
        widget: WidgetId,
        navigation: Navigation,
    },
    Reparent {
        widget: WidgetId,
        parent: Option<WidgetId>,
        layer: Option<Layer>,
    },
    SetLayerFocus {
        layer: Layer,
        focus: Option<WidgetId>,
    },
    AddWidget {
        node: Node,
    },
    DeleteWidget {
        widget: WidgetId,
    },
}

pub(super) fn apply(
    project: &mut Project,
    id: AssetId,
    operation: RuntimeUiEdit,
) -> Result<Change> {
    ensure!(
        project.runtime_ui_asset_ids().any(|target| *target == id),
        "runtime UI document {id} is not referenced by any scene"
    );
    let current = project
        .runtime_ui(&id)
        .with_context(|| format!("runtime UI document {id} has not been loaded"))?;
    let mut document = current.clone();
    match operation {
        RuntimeUiEdit::SetWidget { node } => {
            let current = widget_mut(&mut document, node.id)?;
            *current = node;
        }
        RuntimeUiEdit::SetText { widget, text } => widget_mut(&mut document, widget)?.text = text,
        RuntimeUiEdit::SetLayout { widget, layout } => {
            widget_mut(&mut document, widget)?.layout = layout;
        }
        RuntimeUiEdit::SetState {
            widget,
            disabled,
            hidden,
        } => {
            let node = widget_mut(&mut document, widget)?;
            node.disabled = disabled;
            node.hidden = hidden;
        }
        RuntimeUiEdit::SetNavigation { widget, navigation } => {
            widget_mut(&mut document, widget)?.navigation = navigation;
        }
        RuntimeUiEdit::Reparent {
            widget,
            parent,
            layer,
        } => {
            let node = widget_mut(&mut document, widget)?;
            node.parent = parent;
            node.layer = layer;
        }
        RuntimeUiEdit::SetLayerFocus { layer, focus } => {
            set_layer_focus(&mut document, layer, focus)
        }
        RuntimeUiEdit::AddWidget { node } => document.nodes.push(node),
        RuntimeUiEdit::DeleteWidget { widget } => delete_widget(&mut document, widget)?,
    }

    if same_document(Some(&document), Some(current)) {
        let previous = project.runtime_ui_overrides.get(&id).cloned();
        return Ok(Change::RuntimeUi(id, previous));
    }
    crate::runtime_ui::validate_document(&id, &document)?;
    project.validate_scene_ui(&id, &document)?;
    {
        let existing: HashSet<_> = current.image_textures().collect();
        let mut added = document
            .image_textures()
            .filter(|texture| !existing.contains(texture))
            .peekable();
        if added.peek().is_some() {
            let root = project
                .cooked_asset_root
                .as_deref()
                .context("project has no cooked assets directory")?;
            let textures = project.read_ui_image_textures(&CookedAssetDir::open(root)?, added)?;
            project.textures.extend(textures);
        }
    }
    let previous = if same_document(project.ui_documents.get(&id), Some(&document)) {
        project.runtime_ui_overrides.remove(&id)
    } else {
        project.runtime_ui_overrides.insert(id.clone(), document)
    };
    Ok(Change::RuntimeUi(id, previous))
}

pub(super) fn same_document(a: Option<&Document>, b: Option<&Document>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same_authored_values(b),
        _ => false,
    }
}

fn widget_mut(document: &mut Document, id: WidgetId) -> Result<&mut Node> {
    document
        .nodes
        .iter_mut()
        .find(|node| node.id == id)
        .with_context(|| format!("unknown UI widget {id}"))
}

fn set_layer_focus(document: &mut Document, layer: Layer, focus: Option<WidgetId>) {
    if let Some(index) = document
        .layers
        .iter()
        .position(|config| config.layer == layer)
    {
        if focus.is_none() && document.layers[index].policy.is_none() {
            document.layers.remove(index);
        } else {
            document.layers[index].focus = focus;
        }
    } else if focus.is_some() {
        document.layers.push(LayerConfig {
            layer,
            focus,
            policy: None,
        });
    }
}

fn delete_widget(document: &mut Document, id: WidgetId) -> Result<()> {
    widget_mut(document, id)?;
    let mut deleted = HashSet::from([id]);
    loop {
        let before = deleted.len();
        for node in &document.nodes {
            if node.parent.is_some_and(|parent| deleted.contains(&parent)) {
                deleted.insert(node.id);
            }
        }
        if deleted.len() == before {
            break;
        }
    }
    document.nodes.retain(|node| !deleted.contains(&node.id));
    for node in &mut document.nodes {
        let Navigation {
            up,
            down,
            left,
            right,
        } = &mut node.navigation;
        for target in [up, down, left, right] {
            *target = target.filter(|id| !deleted.contains(id));
        }
    }
    for config in &mut document.layers {
        config.focus = config.focus.filter(|id| !deleted.contains(id));
    }
    Ok(())
}
