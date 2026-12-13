use anyhow::{Context, Result};
use zeph_asset::AssetId;
use zeph_render::{GameplayValue, Project, Scene};
use zeph_ui::{Anchor, Intent, Layer, Layout, Node, Rect, Ui, Widget, WidgetId, menu::Menu};

use super::{DocumentTree, attachment};
use crate::preview::PreviewSettings;

#[derive(Debug)]
pub(super) struct NoRoom;

impl std::fmt::Display for NoRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Make room for Restart on Pause in UI Design or clear the Restart option.")
    }
}

impl std::error::Error for NoRoom {}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Restart {
    Unavailable,
    RequiresHints,
    Gameplay,
    Available,
}

impl Restart {
    pub(super) fn availability<'a>(scene: &Scene, tree: &DocumentTree<'a>, node: &'a Node) -> Self {
        let mut availability = Self::Available;
        for member in tree.ancestry(node) {
            if member.hidden || member.disabled {
                return Self::Unavailable;
            }
            if scene.gameplay_visibility(member.id).is_some() {
                availability = Self::Gameplay;
            } else if member.visible_if.is_some() && availability == Self::Available {
                availability = Self::RequiresHints;
            }
        }
        availability
    }

    pub(super) fn condition(self) -> Option<&'static str> {
        match self {
            Self::RequiresHints => Some("Restart is hidden when Control hints are off."),
            Self::Gameplay => Some("Restart visibility can change during gameplay."),
            Self::Unavailable | Self::Available => None,
        }
    }
}

pub(super) fn is_restart(node: &Node) -> bool {
    match &node.kind {
        Widget::Button {
            intent: Intent::HostAction { id },
        } => id.as_str() == "scene/restart",
        Widget::Button {
            intent: Intent::ActionList { actions },
        } => actions.iter().any(|id| id.as_str() == "scene/restart"),
        _ => false,
    }
}

const SIZE: [f32; 2] = [116.0, 42.0];

pub(super) fn restart_node(id: WidgetId) -> Result<Node> {
    Ok(Node {
        id,
        layer: Some(Layer::Pause),
        kind: Widget::Button {
            intent: Intent::HostAction {
                id: AssetId::parse("scene/restart")?,
            },
        },
        text: "Restart".into(),
        layout: Layout {
            anchor: [Anchor::End, Anchor::End],
            offset: [-20.0, -20.0],
            size: Some(SIZE),
            ..Layout::default()
        },
        ..Node::default()
    })
}

fn collect_controls(ui: &Ui, occupied: &mut Vec<Rect>) {
    for item in ui.items() {
        if item.layer == Layer::Pause && ui.document().nodes[item.node_index].kind.interactive() {
            occupied.push(item.rect.intersect(item.clip));
        }
    }
}

pub(super) fn place(
    node: &mut Node,
    project: &Project,
    id: &AssetId,
    preview: PreviewSettings,
) -> Result<()> {
    let document = project.runtime_ui(id).context("Missing Pause document")?;
    let mut menu = Menu::new(document.clone())?;
    menu.set_preview(Some((Layer::Pause, preview.insets)));
    let extent = preview.dimensions();
    let mut occupied = Vec::new();
    // Hiding a hint can move its siblings in a row, column or grid.
    for control_hints in [true, false] {
        let mut settings = menu.snapshot().saved;
        settings.control_hints = control_hints;
        menu.use_replay_settings(settings)?;
        menu.layout(extent, [0.0; 4])?;
        collect_controls(menu.ui(), &mut occupied);
    }
    let scale = menu.ui().scale();
    // The expanded design preview ignores gameplay visibility and collapsed sections.
    let mut layouts = std::collections::BTreeSet::new();
    for scene in attachment::document_scenes(project, id) {
        let defaults = project.gameplay_variables_for(scene.entities());
        let hidden: Vec<_> = document
            .nodes
            .iter()
            .filter_map(|member| {
                let rule = scene.gameplay_visibility(member.id)?;
                (defaults.get(&rule.variable) != Some(&GameplayValue::Toggle(rule.visible_when)))
                    .then_some(member.id)
            })
            .collect();
        if !layouts.insert(hidden.clone()) {
            continue;
        }
        let mut ui = Ui::new(document.clone())?;
        for widget in hidden {
            ui.set_hidden(widget, true)?;
        }
        ui.set_layer(Layer::Pause);
        for hints in [true, false] {
            ui.set_toggle(zeph_ui::ToggleSetting::ControlHints, hints);
            ui.layout(extent, scale, preview.insets)?;
            collect_controls(&ui, &mut occupied);
        }
    }
    choose_offset(node, occupied, preview, scale)
}

fn choose_offset(
    node: &mut Node,
    mut occupied: Vec<Rect>,
    preview: PreviewSettings,
    scale: f32,
) -> Result<()> {
    let [width, height] = preview.dimensions();
    let [left, top, right, bottom] = preview.insets;
    let [w, h] = SIZE.map(|size| size * scale);
    let end = [width - right, height - bottom];
    occupied.sort_by(|a, b| b.max[1].total_cmp(&a.max[1]));
    // Try the usual margins first, then allow an exact fit against the edges.
    for (margin, gap) in [(20.0, 10.0), (0.0, 0.0)] {
        let mut columns = vec![margin];
        columns.extend(occupied.iter().map(|r| (end[0] - r.min[0]) / scale + gap));
        columns.sort_by(f32::total_cmp);
        columns.dedup();
        for x in columns {
            let right_edge = end[0] - x * scale;
            if right_edge - w < left || x > Layout::MAX_OFFSET {
                break;
            }
            let mut y = margin;
            for other in &occupied {
                let bottom_edge = end[1] - y * scale;
                let slot = Rect {
                    min: [right_edge - w, bottom_edge - h],
                    max: [right_edge, bottom_edge],
                };
                if !other.intersect(slot).is_empty() {
                    y = (end[1] - other.min[1]) / scale + gap;
                }
            }
            if end[1] - y * scale - h >= top && y <= Layout::MAX_OFFSET {
                node.layout.offset = [-x, -y];
                return Ok(());
            }
        }
    }
    anyhow::bail!(NoRoom)
}
