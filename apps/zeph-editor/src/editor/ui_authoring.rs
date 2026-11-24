use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeph_asset::AssetId;
use zeph_render::editing::{EditCommand, EditSession, RuntimeUiEdit};
use zeph_rhi::Extent;
use zeph_ui::{Document, Intent, Layer, Node, Widget, WidgetId};

use super::{Editor, MUTED, assets::AssetPicker};
use crate::preview::SIZE;

mod inspector;
pub(super) mod preview;

use preview::PreviewInspection;
pub(super) use preview::PreviewSettings;

pub(super) const EDIT_RUNTIME_UI: &str = "edit_runtime_ui";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WidgetSelection {
    pub document: AssetId,
    pub widget: WidgetId,
}

#[derive(Default)]
pub(super) struct Authoring {
    selection: Option<WidgetSelection>,
    settings: Option<PreviewSettings>,
    focus_guides: bool,
    inspection: Option<PreviewInspection>,
    draft: Option<Draft>,
    image_picker: AssetPicker,
}

struct Draft {
    original: Node,
    value: Node,
}

const LAYERS: [Layer; 4] = [Layer::Hud, Layer::Pause, Layer::Settings, Layer::Confirm];

impl Authoring {
    pub fn invalidate(&mut self) {
        self.inspection = None;
    }

    fn preview(&mut self, document: &Document) -> Result<&PreviewInspection> {
        if self.inspection.is_none() {
            self.inspection = Some(PreviewInspection::new(
                self.settings.unwrap_or_default(),
                document,
            )?);
        }
        self.inspection
            .as_ref()
            .context("Runtime UI preview is unavailable")
    }

    fn select(&mut self, document: &AssetId, node: Option<&Node>) {
        self.selection = node.map(|node| WidgetSelection {
            document: document.clone(),
            widget: node.id,
        });
        self.draft = node.map(|node| Draft {
            original: node.clone(),
            value: node.clone(),
        });
    }

    fn synchronize_selection(&mut self, current: Option<(&AssetId, &Document)>) {
        let Some((id, document)) = current else {
            self.selection = None;
            self.draft = None;
            return;
        };
        let selected = self
            .selection
            .as_ref()
            .filter(|selection| &selection.document == id)
            .and_then(|selection| {
                document
                    .nodes
                    .iter()
                    .find(|node| node.id == selection.widget)
            });
        let current = match (selected, self.draft.as_ref()) {
            (Some(node), Some(draft)) => node.same_authored_values(&draft.original),
            (None, None) => true,
            _ => false,
        };
        if !current {
            self.select(id, selected);
        }
    }
}

pub(super) fn document_for_scene<'a>(
    session: &'a EditSession,
    scene: &str,
) -> Option<(&'a AssetId, &'a Document)> {
    let project = session.project();
    let index = project.scene_index(Some(scene)).ok()?;
    let id = project.scenes[index].runtime_ui_id()?;
    Some((id, project.runtime_ui(id)?))
}

impl Editor {
    pub(super) fn invalidate_ui_authoring(&mut self) {
        self.ui_authoring.invalidate();
        self.ui_authoring
            .synchronize_selection(document_for_scene(&self.session, &self.selected));
    }

    pub(super) fn runtime_ui_preview(&self) -> Option<PreviewSettings> {
        if !self.play.active() && document_for_scene(&self.session, &self.selected).is_some() {
            self.ui_authoring.settings
        } else {
            None
        }
    }

    pub(super) fn preview_extent(&self) -> Extent {
        if let Some(session) = self.play.session.as_ref() {
            return session.extent();
        }
        self.runtime_ui_preview()
            .map_or(SIZE, |settings| settings.extent())
    }

    pub(super) fn set_ui_preview(&mut self, settings: Option<PreviewSettings>) -> Result<()> {
        self.ensure_editing()?;
        if let Some(settings) = settings {
            ensure!(
                document_for_scene(&self.session, &self.selected).is_some(),
                "This scene has no runtime UI"
            );
            settings.validate()?;
        }
        if self.ui_authoring.settings == settings {
            return Ok(());
        }
        if settings.is_some() {
            self.terrain_tools.enabled = false;
        }
        self.ui_authoring.settings = settings;
        self.ui_authoring.invalidate();
        self.navigation.abandon_capture();
        self.preview_pending = true;
        Ok(())
    }

    pub(super) fn open_ui_authoring(&mut self) -> Result<()> {
        self.set_ui_preview(Some(self.ui_authoring.settings.unwrap_or_default()))
    }

    pub(super) fn set_ui_focus_guides(&mut self, visible: bool) {
        self.ui_authoring.focus_guides = visible;
    }

    pub(super) fn selected_ui_widget(&self) -> Option<&WidgetSelection> {
        self.ui_authoring.selection.as_ref()
    }

    pub(super) fn select_ui_widget(&mut self, selection: Option<WidgetSelection>) -> Result<()> {
        self.ensure_editing()?;
        let Some(selection) = selection else {
            self.ui_authoring.selection = None;
            self.ui_authoring.draft = None;
            return Ok(());
        };
        let (id, document) = document_for_scene(&self.session, &self.selected)
            .context("This scene has no runtime UI")?;
        ensure!(
            selection.document == *id,
            "The widget is not in the active runtime UI document"
        );
        let node = document
            .nodes
            .iter()
            .find(|node| node.id == selection.widget)
            .context("The widget no longer exists")?;
        let layer = effective_layer(document, node);
        if self.ui_authoring.selection.as_ref() != Some(&selection) {
            self.ui_authoring.select(id, Some(node));
        }
        if let Some(current) = self
            .runtime_ui_preview()
            .filter(|settings| settings.layer != layer)
        {
            self.set_ui_preview(Some(PreviewSettings { layer, ..current }))?;
        }
        Ok(())
    }

    pub(super) fn inspect_ui_authoring(&mut self) -> Result<Value> {
        let current = document_for_scene(&self.session, &self.selected);
        self.ui_authoring.synchronize_selection(current);
        let Some((id, document)) = current else {
            return Ok(json!({"document": null, "selection": null, "preview": null}));
        };
        let state = &mut self.ui_authoring;
        let preview = serde_json::to_value(state.preview(document)?)?;
        Ok(json!({
            "document_id": id,
            "document": document,
            "selection": state.selection,
            "preview_enabled": state.settings.is_some() && !self.play.active(),
            "focus_guides": state.focus_guides,
            "preview": preview,
        }))
    }

    pub(super) fn pick_ui_widget(&mut self, position: [f32; 2]) -> Result<Value> {
        self.ensure_editing()?;
        let (id, document) = document_for_scene(&self.session, &self.selected)
            .context("This scene has no runtime UI")?;
        let extent = self.preview_extent();
        ensure!(
            (0.0..extent.width as f32).contains(&position[0])
                && (0.0..extent.height as f32).contains(&position[1]),
            "Widget pick position is outside the preview",
        );
        let hit = self.ui_authoring.preview(document)?.widget_at(position);
        let selection = hit.map(|widget| WidgetSelection {
            document: id.clone(),
            widget,
        });
        self.select_ui_widget(selection)?;
        Ok(json!({"hit": hit, "selection": self.selected_ui_widget()}))
    }

    pub(super) fn draw_ui_guides(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        if self.runtime_ui_preview().is_none() {
            return;
        }
        let Some((_, document)) = document_for_scene(&self.session, &self.selected) else {
            return;
        };
        let state = &mut self.ui_authoring;
        let selected = state.selection.as_ref().map(|selection| selection.widget);
        let show_focus = state.focus_guides;
        if let Ok(inspection) = state.preview(document) {
            preview::paint_guides(ui, rect, inspection, selected, show_focus);
        }
    }

    pub(super) fn ui_authoring_panel(&mut self, ui: &mut egui::Ui) {
        let Some((id, document)) = document_for_scene(&self.session, &self.selected) else {
            ui.label("Open a scene with a runtime UI document.");
            return;
        };
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let project = self.session.project();
        let shaped_font = project
            .scene_index(Some(&self.selected))
            .ok()
            .is_some_and(|index| project.scenes[index].uses_shaped_ui_font());
        let state = &mut self.ui_authoring;
        let textures = self.assets.textures();
        state.synchronize_selection(Some((id, document)));
        let document_id = id.clone();
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("runtime-ui-authoring")
            .show(ui, |ui| {
                ui.label(egui::RichText::new(id.as_str()).monospace().color(MUTED));
                ui.add_enabled_ui(editable, |ui| {
                    action = state.panel(ui, document, textures, shaped_font);
                });
            });
        let result = match action {
            Some(PanelAction::Preview(settings)) => self.set_ui_preview(settings),
            Some(PanelAction::Select(widget)) => self.select_ui_widget(Some(WidgetSelection {
                document: document_id,
                widget,
            })),
            Some(PanelAction::Test) => self.invoke_action(super::actions::TEST_UI, None),
            Some(PanelAction::Edit(operation)) => {
                let added = match &operation {
                    RuntimeUiEdit::AddWidget { node } => Some(node.id),
                    _ => None,
                };
                let command = EditCommand::EditRuntimeUi {
                    document: document_id.clone(),
                    operation,
                };
                self.invoke_action(EDIT_RUNTIME_UI, Some(command))
                    .and_then(|()| {
                        if let Some(widget) = added {
                            self.select_ui_widget(Some(WidgetSelection {
                                document: document_id,
                                widget,
                            }))?;
                        }
                        Ok(())
                    })
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            self.error = Some(format!("Runtime UI: {error:#}"));
        }
    }
}

enum PanelAction {
    Preview(Option<PreviewSettings>),
    Select(WidgetId),
    Edit(RuntimeUiEdit),
    Test,
}

impl Authoring {
    fn panel(
        &mut self,
        ui: &mut egui::Ui,
        document: &Document,
        textures: &Arc<[AssetId]>,
        shaped_font: bool,
    ) -> Option<PanelAction> {
        let mut enabled = self.settings.is_some();
        if ui.checkbox(&mut enabled, "Authoring preview").changed() {
            return Some(PanelAction::Preview(enabled.then(PreviewSettings::default)));
        }
        let settings = self.settings.unwrap_or_default();
        let configured = inspector::preview_controls(ui, settings, enabled, &mut self.focus_guides);
        if let Some(configured) = configured {
            return Some(PanelAction::Preview(Some(configured)));
        }
        if ui
            .add_enabled(enabled, egui::Button::new("Test at preview size"))
            .clicked()
        {
            return Some(PanelAction::Test);
        }
        ui.separator();
        ui.heading("Widgets");
        let selected = self.selection.as_ref().map(|selection| selection.widget);
        if let Some(widget) = hierarchy(ui, document, selected, settings.layer) {
            return Some(PanelAction::Select(widget));
        }
        let current = document.nodes.iter().find(|node| Some(node.id) == selected);
        let layer = current.map_or(settings.layer, |node| effective_layer(document, node));
        let parent = current.and_then(|node| {
            if node.kind == Widget::Panel {
                Some(node.id)
            } else {
                node.parent
            }
        });
        let mut add = None;
        ui.menu_button(
            if parent.is_some() {
                "Add child"
            } else {
                "Add root"
            },
            |ui| {
                for (name, kind, text) in [
                    ("Panel", Widget::Panel, ""),
                    ("Label", Widget::Label, "LABEL"),
                    (
                        "Button",
                        Widget::Button {
                            intent: default_intent(layer),
                        },
                        "BUTTON",
                    ),
                ] {
                    if ui.button(name).clicked() {
                        add = Some((kind, text));
                        ui.close();
                    }
                }
                if layer == Layer::Settings && ui.button("Scale slider").clicked() {
                    add = Some((
                        Widget::Slider {
                            setting: zeph_ui::Setting::UiScale,
                            min: 0.75,
                            max: 1.5,
                            step: 0.125,
                            value: 1.0,
                        },
                        "UI SCALE",
                    ));
                    ui.close();
                }
                if shaped_font && ui.button("Unicode label").clicked() {
                    add = Some((Widget::ShapedLabel { wrap: true }, "Label"));
                    ui.close();
                }
                if ui
                    .add_enabled(!textures.is_empty(), egui::Button::new("Image"))
                    .clicked()
                {
                    add = Some((Widget::Image, ""));
                    ui.close();
                }
                if layer == Layer::Settings && ui.button("Control hints toggle").clicked() {
                    add = Some((
                        Widget::Toggle {
                            setting: zeph_ui::ToggleSetting::ControlHints,
                        },
                        "CONTROL HINTS",
                    ));
                    ui.close();
                }
                if layer == Layer::Settings && ui.button("Scale preset list").clicked() {
                    add = Some((
                        Widget::ChoiceList {
                            setting: zeph_ui::Setting::UiScale,
                            rows: 3,
                        },
                        "",
                    ));
                    ui.close();
                }
                if layer == Layer::Settings
                    && ui
                        .add_enabled(
                            !document
                                .nodes
                                .iter()
                                .any(|node| node.kind == Widget::TextEntry),
                            egui::Button::new("Profile name field"),
                        )
                        .clicked()
                {
                    add = Some((Widget::TextEntry, "TYPE A NAME"));
                    ui.close();
                }
            },
        );
        if let Some((kind, text)) = add
            && let Some(id) = (1..=zeph_ui::MAX_NODES as u32 + 1)
                .find(|id| document.nodes.iter().all(|node| node.id != *id))
        {
            return Some(PanelAction::Edit(RuntimeUiEdit::AddWidget {
                node: Node {
                    id,
                    parent,
                    layer: parent.is_none().then_some(layer),
                    kind,
                    text: text.into(),
                    image: if kind == Widget::Image {
                        textures.first().cloned().map(|texture| {
                            Box::new(zeph_ui::Image {
                                texture,
                                fit: Default::default(),
                                alpha: Default::default(),
                            })
                        })
                    } else {
                        None
                    },
                    choices: if matches!(kind, Widget::ChoiceList { .. }) {
                        [75, 100, 125, 150]
                            .into_iter()
                            .map(|percent| zeph_ui::Choice {
                                label: format!("{percent}%"),
                                value: percent as f32 / 100.0,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                },
            }));
        }
        let draft = self.draft.as_mut()?;
        ui.separator();
        ui.push_id(draft.value.id, |ui| {
            inspector::widget(ui, document, layer, &mut draft.value);
            if let Some(image) = draft.value.image.as_mut() {
                inspector::image(ui, image, &mut self.image_picker, textures);
            }
        });
        let mut edit = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !draft.value.same_authored_values(&draft.original),
                    egui::Button::new("Apply widget"),
                )
                .clicked()
            {
                edit = Some(RuntimeUiEdit::SetWidget {
                    node: draft.value.clone(),
                });
            }
            if ui.button("Delete widget and children").clicked() {
                edit = Some(RuntimeUiEdit::DeleteWidget {
                    widget: draft.value.id,
                });
            }
        });
        edit.or_else(|| inspector::layer_focus(ui, document, layer))
            .map(PanelAction::Edit)
    }
}

fn effective_layer<'a>(document: &'a Document, mut node: &'a Node) -> Layer {
    while let Some(parent) = node.parent
        && let Some(next) = document
            .nodes
            .iter()
            .find(|candidate| candidate.id == parent)
    {
        node = next;
    }
    node.layer.unwrap_or_default()
}

fn default_intent(layer: Layer) -> Intent {
    match layer {
        Layer::Hud => Intent::Pause,
        Layer::Pause => Intent::Resume,
        Layer::Settings => Intent::CancelSettings,
        Layer::Confirm => Intent::CancelConfirm,
    }
}

fn hierarchy(
    ui: &mut egui::Ui,
    document: &Document,
    selected: Option<WidgetId>,
    layer: Layer,
) -> Option<WidgetId> {
    let mut branches = BTreeMap::<Option<WidgetId>, Vec<&Node>>::new();
    for node in &document.nodes {
        branches.entry(node.parent).or_default().push(node);
    }
    let mut clicked = None;
    for active_layer in LAYERS {
        let has_selection = selected
            .and_then(|id| document.nodes.iter().find(|node| node.id == id))
            .is_some_and(|node| effective_layer(document, node) == active_layer);
        egui::CollapsingHeader::new(inspector::layer_label(active_layer))
            .default_open(active_layer == layer || has_selection)
            .show(ui, |ui| {
                for node in branches
                    .get(&None)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|node| node.layer.unwrap_or_default() == active_layer)
                {
                    draw_branch(ui, node, &branches, selected, &mut clicked);
                }
            });
    }
    clicked
}

fn draw_branch(
    ui: &mut egui::Ui,
    node: &Node,
    branches: &BTreeMap<Option<WidgetId>, Vec<&Node>>,
    selected: Option<WidgetId>,
    clicked: &mut Option<WidgetId>,
) {
    ui.push_id(node.id, |ui| {
        let name = inspector::widget_label(node);
        if ui
            .add(egui::Button::selectable(selected == Some(node.id), name).truncate())
            .clicked()
        {
            *clicked = Some(node.id);
        }
        if let Some(children) = branches.get(&Some(node.id)) {
            ui.indent("children", |ui| {
                for child in children {
                    draw_branch(ui, child, branches, selected, clicked);
                }
            });
        }
    });
}
