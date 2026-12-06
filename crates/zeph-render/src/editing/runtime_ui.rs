use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, CookedAssetDir, RuntimeAssetDir};
use zeph_ui::{
    ButtonAppearance, ButtonFills, ButtonSounds, Document, Intent, Layer, LayerConfig, LayerPolicy,
    Layout, Navigation, Node, SCHEMA_VERSION, TextStyle, Widget, WidgetBranch, WidgetId,
};

use super::changes::Change;
use crate::Project;

mod create;
mod finish;
mod linked;

pub use create::RuntimeUiStarter;
pub(super) use create::{
    AttachmentChange, create, link, set_default, set_mode, set_script_widget, set_startup_page,
};
pub(super) use finish::{add_goal_trigger, make_finish_marker};
pub(super) use linked::LinkedChange;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SiblingPlacement {
    Before,
    After,
}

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
    CreateTextStyle {
        name: String,
        widget: WidgetId,
    },
    SetTextStyle {
        name: String,
        typography: Box<TextStyle>,
    },
    DeleteTextStyle {
        name: String,
    },
    CreateButtonAppearance {
        name: String,
        widget: WidgetId,
    },
    SetButtonFills {
        name: String,
        fills: Box<ButtonFills>,
    },
    SetButtonSounds {
        name: String,
        sounds: Box<ButtonSounds>,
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
    ReorderWidget {
        widget: WidgetId,
        sibling: WidgetId,
        placement: SiblingPlacement,
    },
    SetLayerFocus {
        layer: Layer,
        focus: Option<WidgetId>,
    },
    SetStartupLayer {
        layer: Layer,
    },
    SetReferenceResolution {
        resolution: Option<[u32; 2]>,
    },
    AddPage {
        page: Layer,
    },
    DuplicatePage {
        source: Layer,
        page: Layer,
    },
    DeletePage {
        page: Layer,
    },
    SetPagePolicy {
        page: Layer,
        policy: LayerPolicy,
    },
    AddWidget {
        node: Node,
    },
    DuplicateWidgetBranch {
        widget: WidgetId,
    },
    PasteWidgetBranch {
        branch: Box<WidgetBranch>,
        page: Layer,
        parent: Option<WidgetId>,
    },
    DefineComponent {
        name: String,
        widget: WidgetId,
    },
    InsertComponent {
        name: String,
        page: Layer,
        parent: Option<WidgetId>,
    },
    ResetComponentWidget {
        widget: WidgetId,
    },
    MakeComponentIndependent {
        widget: WidgetId,
    },
    RemoveComponentSource {
        widget: WidgetId,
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
    let deleted_style = match &operation {
        RuntimeUiEdit::DeleteTextStyle { name } => Some(name.clone()),
        _ => None,
    };
    match operation {
        operation @ (RuntimeUiEdit::DefineComponent { .. }
        | RuntimeUiEdit::InsertComponent { .. }
        | RuntimeUiEdit::ResetComponentWidget { .. }
        | RuntimeUiEdit::MakeComponentIndependent { .. }
        | RuntimeUiEdit::RemoveComponentSource { .. }) => {
            return linked::apply(project, id, document, operation);
        }
        RuntimeUiEdit::DuplicateWidgetBranch { widget } => {
            let mut placement = None;
            current.visit_widgets(|node, page| {
                if node.id == widget {
                    placement = Some((page, node.parent));
                }
            })?;
            let (page, parent) = placement.context("The source widget no longer exists")?;
            let copy =
                WidgetBranch::capture(current, widget)?.insert(&mut document, page, parent)?;
            reorder_widget(&mut document, copy, widget, SiblingPlacement::After)?;
        }
        RuntimeUiEdit::PasteWidgetBranch {
            branch,
            page,
            parent,
        } => {
            branch.insert(&mut document, page, parent)?;
        }
        RuntimeUiEdit::SetWidget { node } => {
            let current = widget_mut(&mut document, node.id)?;
            *current = node;
        }
        RuntimeUiEdit::SetText { widget, text } => widget_mut(&mut document, widget)?.text = text,
        RuntimeUiEdit::CreateTextStyle { name, widget } => {
            TextStyle::validate_name(&name)?;
            ensure!(
                !document.text_styles.contains_key(&name),
                "Text style {name:?} already exists"
            );
            let node = widget_mut(&mut document, widget)?;
            ensure!(
                node.supports_text_style() && node.text_style.is_none(),
                "Choose a widget with local typography"
            );
            let values = node.text_style_values();
            node.link_text_style(name.clone());
            document.text_styles.insert(name, values);
        }
        RuntimeUiEdit::SetTextStyle { name, typography } => {
            *document
                .text_styles
                .get_mut(&name)
                .with_context(|| format!("Unknown UI text style {name:?}"))? = *typography;
        }
        RuntimeUiEdit::DeleteTextStyle { name } => {
            let values = document
                .text_styles
                .remove(&name)
                .with_context(|| format!("Unknown UI text style {name:?}"))?;
            for node in &mut document.nodes {
                if node.text_style.as_deref() == Some(name.as_str()) {
                    node.unlink_text_style(values.clone());
                }
            }
        }
        RuntimeUiEdit::CreateButtonAppearance { name, widget } => {
            ButtonAppearance::validate_name(&name)?;
            ensure!(
                !document.button_appearances.contains_key(&name),
                "Button appearance {name:?} already exists"
            );
            let node = widget_mut(&mut document, widget)?;
            ensure!(
                matches!(node.kind, Widget::Button { .. }) && node.button_appearance.is_none(),
                "Choose a button using the default or local appearance"
            );
            let fills = node
                .button_fills
                .take()
                .map(|fills| *fills)
                .unwrap_or_default();
            node.button_appearance = Some(name.clone().into_boxed_str());
            document.button_appearances.insert(
                name,
                ButtonAppearance {
                    fills,
                    ..Default::default()
                },
            );
        }
        RuntimeUiEdit::SetButtonFills { name, fills } => {
            document
                .button_appearances
                .get_mut(&name)
                .with_context(|| format!("Unknown UI button appearance {name:?}"))?
                .fills = *fills;
        }
        RuntimeUiEdit::SetButtonSounds { name, sounds } => {
            document
                .button_appearances
                .get_mut(&name)
                .with_context(|| format!("Unknown UI button appearance {name:?}"))?
                .sounds = *sounds;
        }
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
        RuntimeUiEdit::ReorderWidget {
            widget,
            sibling,
            placement,
        } => reorder_widget(&mut document, widget, sibling, placement)?,
        RuntimeUiEdit::SetLayerFocus { layer, focus } => {
            ensure!(
                document.has_layer(layer),
                "Unknown runtime UI page {}",
                layer.as_str()
            );
            set_layer_focus(&mut document, layer, focus)
        }
        RuntimeUiEdit::SetStartupLayer { layer } => {
            document.startup_layer = layer;
            if layer == Layer::Pause {
                document.schema_version = document.schema_version.max(2);
            }
        }
        RuntimeUiEdit::SetReferenceResolution { resolution } => {
            document.reference_resolution = resolution;
        }
        RuntimeUiEdit::AddPage { page } => {
            ensure!(matches!(page, Layer::Named(_)), "Choose a new page ID");
            ensure!(
                !document.has_layer(page),
                "Page {} already exists",
                page.as_str()
            );
            document.layers.push(LayerConfig {
                layer: page,
                focus: None,
                policy: None,
            });
        }
        RuntimeUiEdit::DuplicatePage { source, page } => {
            duplicate_page(&mut document, source, page)?
        }
        RuntimeUiEdit::DeletePage { page } => delete_page(&mut document, page)?,
        RuntimeUiEdit::SetPagePolicy { page, policy } => {
            let config = document
                .layers
                .iter_mut()
                .find(|config| config.layer == page)
                .filter(|_| matches!(page, Layer::Named(_)))
                .context("Choose an existing named page")?;
            config.policy = (policy != page.default_policy()).then_some(policy);
        }
        RuntimeUiEdit::AddWidget { node } => document.nodes.push(node),
        RuntimeUiEdit::DeleteWidget { widget } => delete_widget(&mut document, widget)?,
    }
    if document.named_pages().next().is_some()
        || document.nodes.iter().any(|node| {
            matches!(
                node.kind,
                Widget::Button {
                    intent: Intent::OpenPage { .. } | Intent::Back | Intent::ActionList { .. }
                }
            )
        })
    {
        document.schema_version = SCHEMA_VERSION;
    } else if document.nodes.iter().any(|node| {
        matches!(
            node.kind,
            Widget::Button {
                intent: Intent::HostAction { .. }
            }
        )
    }) {
        document.schema_version = document.schema_version.max(2);
    }

    if !project.runtime_ui_components.is_empty() {
        return linked::update(project, id, document, deleted_style.as_deref());
    }
    if same_document(Some(&document), Some(current)) {
        let previous = project.runtime_ui_overrides.get(&id).cloned();
        return Ok(Change::RuntimeUi(id, previous));
    }
    validate_dependencies(project, &id, &document)?.publish(project);
    let previous = if same_document(project.ui_documents.get(&id), Some(&document)) {
        project.runtime_ui_overrides.remove(&id)
    } else {
        project.runtime_ui_overrides.insert(id.clone(), document)
    };
    Ok(Change::RuntimeUi(id, previous))
}

#[derive(Default)]
struct UiDependencies {
    textures: HashMap<AssetId, zeph_asset::Texture>,
    typefaces: HashMap<AssetId, std::sync::Arc<crate::runtime_ui::typefaces::LoadedTypeface>>,
    button_sounds: HashMap<AssetId, std::path::PathBuf>,
}

impl UiDependencies {
    fn publish(self, project: &mut Project) {
        project.textures.extend(self.textures);
        project.ui_typefaces.extend(self.typefaces);
        project.button_sound_paths.extend(self.button_sounds);
    }
}

fn validate_dependencies(
    project: &Project,
    id: &AssetId,
    document: &Document,
) -> Result<UiDependencies> {
    crate::runtime_ui::validate_document(id, document)?;
    project.validate_scene_ui(id, document)?;
    let textures = {
        let existing: HashSet<_> = project
            .runtime_ui(id)
            .into_iter()
            .flat_map(Document::image_textures)
            .collect();
        let mut added = document
            .image_textures()
            .filter(|texture| !existing.contains(texture))
            .peekable();
        if added.peek().is_some() {
            let root = project
                .cooked_asset_root
                .as_deref()
                .context("project has no cooked assets directory")?;
            project.read_ui_image_textures(&CookedAssetDir::open(root)?, added)?
        } else {
            Default::default()
        }
    };
    crate::runtime_ui::images::validate_layouts(document, |id| {
        textures
            .get(id)
            .or_else(|| project.textures.get(id))
            .map(zeph_asset::Texture::dimensions)
    })?;
    let typefaces = {
        let mut ids = document
            .typefaces()
            .filter(|id| !project.ui_typefaces.contains_key(*id))
            .peekable();
        if ids.peek().is_some() {
            let root = project
                .cooked_asset_root
                .as_deref()
                .context("project has no cooked assets directory")?;
            project.read_ui_typefaces(&CookedAssetDir::open(root)?, ids)?
        } else {
            Default::default()
        }
    };
    let button_sounds = {
        let current: HashSet<_> = project
            .runtime_ui(id)
            .into_iter()
            .flat_map(Document::button_sound_ids)
            .collect();
        let mut added = document
            .button_sound_ids()
            .filter(|id| !current.contains(id))
            .peekable();
        if added.peek().is_some() {
            let root = project
                .cooked_asset_root
                .as_deref()
                .context("project has no runtime assets directory")?;
            crate::runtime_ui::load_button_sound_paths(&RuntimeAssetDir::open(root)?, added)?
        } else {
            Default::default()
        }
    };
    Ok(UiDependencies {
        textures,
        typefaces,
        button_sounds,
    })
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

fn reorder_widget(
    document: &mut Document,
    widget: WidgetId,
    sibling: WidgetId,
    placement: SiblingPlacement,
) -> Result<()> {
    let node_index = |id| {
        document
            .nodes
            .iter()
            .position(|node| node.id == id)
            .with_context(|| format!("unknown UI widget {id}"))
    };
    let from = node_index(widget)?;
    let anchor = node_index(sibling)?;
    let nodes = &mut document.nodes;
    ensure!(
        nodes[from].shares_container(&nodes[anchor]),
        "Reorder Runtime UI widgets within the same container or page"
    );
    if from == anchor {
        return Ok(());
    }
    let after = matches!(placement, SiblingPlacement::After);
    if (from > anchor) == after
        && !nodes[from.min(anchor) + 1..from.max(anchor)]
            .iter()
            .any(|node| node.shares_container(&nodes[from]))
    {
        return Ok(());
    }
    let insertion = anchor + usize::from(after) - usize::from(from < anchor);
    let node = nodes.remove(from);
    nodes.insert(insertion, node);
    Ok(())
}

fn set_layer_focus(document: &mut Document, layer: Layer, focus: Option<WidgetId>) {
    if let Some(index) = document
        .layers
        .iter()
        .position(|config| config.layer == layer)
    {
        if focus.is_none()
            && document.layers[index].policy.is_none()
            && !matches!(layer, Layer::Named(_))
        {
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
    delete_widgets(document, HashSet::from([id]));
    Ok(())
}

fn duplicate_page(document: &mut Document, source: Layer, page: Layer) -> Result<()> {
    let source_config = document
        .layer_config(source)
        .filter(|_| matches!(source, Layer::Named(_)))
        .context("Choose an existing named page")?;
    ensure!(matches!(page, Layer::Named(_)), "Choose a new page ID");
    ensure!(
        !document.has_layer(page),
        "Page {} already exists",
        page.as_str()
    );

    let mut copies = Vec::new();
    document.visit_widgets(|node, layer| {
        if layer == source {
            copies.push(node.clone());
        }
    })?;
    let used_ids: HashSet<_> = document.nodes.iter().map(|node| node.id).collect();
    let mut free_ids = (1..=WidgetId::MAX).filter(|id| !used_ids.contains(id));
    let mut ids = HashMap::with_capacity(copies.len());
    for node in &copies {
        ids.insert(
            node.id,
            free_ids.next().context("No free runtime UI widget ID")?,
        );
    }

    let remap = |id| ids[&id];
    for node in &mut copies {
        node.id = remap(node.id);
        node.parent = node.parent.map(remap);
        node.layer = node.layer.map(|_| page);
        let Navigation {
            up,
            down,
            left,
            right,
        } = &mut node.navigation;
        for target in [up, down, left, right] {
            *target = target.map(remap);
        }
        if let Widget::Button {
            intent: Intent::OpenPage { page: target },
        } = &mut node.kind
            && *target == source
        {
            *target = page;
        }
    }
    document.nodes.extend(copies);
    document.layers.push(LayerConfig {
        layer: page,
        focus: source_config.focus.map(remap),
        policy: source_config.policy,
    });
    Ok(())
}

fn delete_page(document: &mut Document, page: Layer) -> Result<()> {
    ensure!(
        matches!(page, Layer::Named(_)) && document.has_layer(page),
        "Choose an existing named page"
    );
    ensure!(
        document.startup_layer != page,
        "Select another startup page before deleting this page"
    );
    let roots = document
        .nodes
        .iter()
        .filter(|node| node.parent.is_none() && node.layer == Some(page))
        .map(|node| node.id)
        .collect();
    delete_widgets(document, roots);
    if let Some(node) = document.nodes.iter().find(|node| {
        matches!(node.kind, Widget::Button { intent: Intent::OpenPage { page: target } } if target == page)
    }) {
        anyhow::bail!("Widget {} still opens page {}", node.id, page.as_str());
    }
    document.layers.retain(|config| config.layer != page);
    Ok(())
}

fn delete_widgets(document: &mut Document, mut deleted: HashSet<WidgetId>) {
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
}
