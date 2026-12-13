use std::sync::Arc;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Project, Scene, editing::RuntimeUiEdit};
use zeph_ui::{Document, Flow, Layer, Node, TextFace, Widget, WidgetId};

use super::{
    Authoring, PanelAction, default_intent, effective_layer, hierarchy, next_widget_id,
    scene_startup_page,
};

#[cfg(test)]
mod tests;
mod widget;

impl Authoring {
    #[expect(
        clippy::too_many_arguments,
        reason = "The panel keeps document, project and inspector placement inputs explicit"
    )]
    pub(super) fn panel(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        document_id: &AssetId,
        document: &Document,
        assets: &super::super::assets::AssetBrowser,
        project: &Project,
        in_inspector: bool,
    ) -> Option<PanelAction> {
        let textures = assets.textures();
        let Some(draft) = &self.draft else {
            self.show_widget_properties = false;
            if in_inspector {
                ui.heading("UI Document");
                return egui::ScrollArea::vertical()
                    .id_salt(("ui-document-settings", document_id.as_str()))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.document_options(ui, scene, document_id, document, project)
                    })
                    .inner;
            }
            return self.widgets_scroll(ui, scene, document_id, document, textures, project);
        };
        let properties = widget::Properties {
            scene,
            document_id,
            document,
            assets,
            project,
            widget: draft.original.id,
        };
        if in_inspector {
            self.show_widget_properties = true;
            return properties.show(ui, self);
        }
        ui.weak(egui::RichText::new(document_id.as_str()).monospace());
        let dirty = draft.dirty();
        let was_showing_properties = self.show_widget_properties;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.show_widget_properties, false, "Widgets");
            ui.selectable_value(
                &mut self.show_widget_properties,
                true,
                if dirty { "Properties *" } else { "Properties" },
            );
        });
        ui.separator();
        if self.show_widget_properties || was_showing_properties && ui.is_enabled() {
            properties.show(ui, self)
        } else {
            self.widgets_scroll(ui, scene, document_id, document, textures, project)
        }
    }

    fn widgets_scroll(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        document_id: &AssetId,
        document: &Document,
        textures: &Arc<[AssetId]>,
        project: &Project,
    ) -> Option<PanelAction> {
        egui::ScrollArea::vertical()
            .id_salt(("runtime-ui-widgets", document_id.as_str()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.widgets(ui, scene, document_id, document, textures, project)
            })
            .inner
    }

    fn widgets(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        document_id: &AssetId,
        document: &Document,
        textures: &Arc<[AssetId]>,
        project: &Project,
    ) -> Option<PanelAction> {
        if let Some(action) = self.document_options(ui, scene, document_id, document, project) {
            return Some(action);
        }
        let layer = self.settings.map_or_else(
            || scene_startup_page(scene, document),
            |settings| settings.layer,
        );
        ui.separator();
        let selected = self.selection.as_ref().map(|selection| selection.widget);
        let creation = WidgetCreation {
            scene,
            document_id,
            document,
            textures,
            project,
        };
        if self.settings.is_none()
            && let Some(action) = creation.menu(
                ui,
                layer,
                document.nodes.iter().find(|node| Some(node.id) == selected),
            )
        {
            return Some(action);
        }
        hierarchy::show(ui, creation, selected, layer)
    }
}

fn component_actions(
    ui: &mut egui::Ui,
    project: &Project,
    document: &AssetId,
    widget: WidgetId,
) -> Option<RuntimeUiEdit> {
    if let Some((_, root)) = project.linked_ui_component(document, widget) {
        if ui.button("Reset component overrides").clicked() {
            return Some(RuntimeUiEdit::ResetComponentWidget { widget });
        }
        if ui.button("Make branch independent").clicked() {
            return Some(RuntimeUiEdit::MakeComponentIndependent { widget: root });
        }
        return None;
    }
    if project.ui_component_source(document, widget).is_some() {
        return ui
            .button("Remove component source")
            .clicked()
            .then_some(RuntimeUiEdit::RemoveComponentSource { widget });
    }
    let field = ui.make_persistent_id(("widget-component-name", document.as_str(), widget));
    let menu = egui::containers::menu::SubMenuButton::new("Create linked component…").config(
        egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
    );
    let (_, submenu) = menu.ui(ui, |ui| {
        let mut name = ui
            .data(|data| data.get_temp::<String>(field))
            .unwrap_or_default();
        let edit = ui.add(egui::TextEdit::singleline(&mut name).hint_text("component-name"));
        name.make_ascii_lowercase();
        let valid = zeph_ui::TextStyle::validate_name(&name).is_ok()
            && !project
                .ui_component_names()
                .any(|existing| existing == name);
        let enter = edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if ui
            .add_enabled(valid, egui::Button::new("Create component"))
            .clicked()
            || valid && enter
        {
            ui.data_mut(|data| data.remove::<String>(field));
            ui.close();
            Some(RuntimeUiEdit::DefineComponent { name, widget })
        } else {
            ui.data_mut(|data| data.insert_temp(field, name));
            None
        }
    });
    submenu.and_then(|shown| shown.inner)
}

pub(super) struct WidgetCreation<'a> {
    pub scene: &'a Scene,
    pub document: &'a Document,
    pub document_id: &'a AssetId,
    pub project: &'a Project,
    pub textures: &'a [AssetId],
}

impl WidgetCreation<'_> {
    pub(super) fn choices_for(
        &self,
        ui: &mut egui::Ui,
        page: Layer,
        current: Option<&Node>,
    ) -> Option<PanelAction> {
        let (layer, parent, _) = self.placement(page, current);
        self.choices(ui, layer, parent)
    }

    pub(super) fn menu(
        &self,
        ui: &mut egui::Ui,
        page: Layer,
        current: Option<&Node>,
    ) -> Option<PanelAction> {
        let (layer, parent, label) = self.placement(page, current);
        ui.menu_button(label, |ui| self.choices(ui, layer, parent))
            .inner
            .flatten()
    }

    pub(super) fn context_menu(
        &self,
        response: &egui::Response,
        page: Layer,
        current: Option<&Node>,
    ) -> Option<PanelAction> {
        let (layer, parent, label) = self.placement(page, current);
        let mut action = None;
        response.context_menu(|ui| {
            if let Some(node) = current {
                let linked_child = self
                    .project
                    .linked_ui_component(self.document_id, node.id)
                    .is_some_and(|(_, root)| root != node.id);
                if ui.button("Copy widget branch").clicked() {
                    action = Some(PanelAction::CopyWidgetBranch(node.id));
                    ui.close();
                    return;
                }
                if !linked_child && ui.button("Duplicate widget branch").clicked() {
                    action = Some(PanelAction::Edit(RuntimeUiEdit::DuplicateWidgetBranch {
                        widget: node.id,
                    }));
                    ui.close();
                    return;
                }
                if let Some(edit) = component_actions(ui, self.project, self.document_id, node.id) {
                    action = Some(PanelAction::Edit(edit));
                    ui.close();
                    return;
                }
                if linked_child {
                    return;
                }
                ui.separator();
            }
            ui.label(egui::RichText::new(label).strong());
            ui.separator();
            action = self.choices(ui, layer, parent);
        });
        action
    }

    pub(super) fn placement(
        &self,
        page: Layer,
        current: Option<&Node>,
    ) -> (Layer, Option<WidgetId>, &'static str) {
        let layer = current.map_or(page, |node| effective_layer(self.document, node));
        if let Some(node) = current
            && let Some((_, root)) = self.project.linked_ui_component(self.document_id, node.id)
            && let Some(root) = self.document.nodes.iter().find(|node| node.id == root)
        {
            return (
                layer,
                root.parent,
                if root.parent.is_some() {
                    "Add sibling"
                } else {
                    "Add root"
                },
            );
        }
        match current {
            Some(node) if node.kind.is_container() => (layer, Some(node.id), "Add child"),
            Some(node) if node.parent.is_some() => (layer, node.parent, "Add sibling"),
            _ => (layer, None, "Add root"),
        }
    }

    fn choices(
        &self,
        ui: &mut egui::Ui,
        layer: Layer,
        parent: Option<WidgetId>,
    ) -> Option<PanelAction> {
        if ui.button("Paste widget branch").clicked() {
            ui.close();
            return Some(PanelAction::PasteWidgetBranch {
                page: layer,
                parent,
            });
        }
        if self.project.ui_component_names().next().is_some()
            && let Some(edit) = ui
                .menu_button("Insert linked component", |ui| {
                    self.project.ui_component_names().find_map(|name| {
                        ui.button(name)
                            .clicked()
                            .then(|| RuntimeUiEdit::InsertComponent {
                                name: name.to_owned(),
                                page: layer,
                                parent,
                            })
                    })
                })
                .inner
                .flatten()
        {
            ui.close();
            return Some(PanelAction::Edit(edit));
        }
        ui.separator();
        let Self {
            scene,
            document,
            textures,
            ..
        } = self;
        let mut add = None;
        for (name, kind, text, flow, scroll_y) in [
            ("Panel", Widget::Panel, "", Flow::Overlay, false),
            ("Row", Widget::Panel, "", Flow::Row, false),
            ("Column", Widget::Panel, "", Flow::Column, false),
            ("Scrolling Column", Widget::Panel, "", Flow::Column, true),
            ("Grid", Widget::Panel, "", Flow::Grid, false),
            (
                "Collapsible Section",
                Widget::Section {
                    initially_open: true,
                },
                "Section",
                Flow::Column,
                false,
            ),
            ("Label", Widget::Label, "LABEL", Flow::Overlay, false),
            (
                "Item list",
                Widget::ItemList {
                    rows: 4,
                    variable: None,
                    selection: None,
                    filter: None,
                    show_icons: false,
                },
                "",
                Flow::Overlay,
                false,
            ),
            (
                "Progress Bar",
                Widget::ProgressBar {
                    bar: Box::default(),
                },
                "",
                Flow::Overlay,
                false,
            ),
            (
                "Button",
                Widget::Button {
                    intent: default_intent(layer),
                },
                "BUTTON",
                Flow::Overlay,
                false,
            ),
        ] {
            if ui.button(name).clicked() {
                add = Some((kind, text, flow, scroll_y));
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
                Flow::Overlay,
                false,
            ));
            ui.close();
        }
        if scene.uses_shaped_ui_font() && ui.button("Unicode label").clicked() {
            add = Some((
                Widget::ShapedLabel { wrap: true },
                "Label",
                Flow::Overlay,
                false,
            ));
            ui.close();
        }
        if ui
            .add_enabled(!textures.is_empty(), egui::Button::new("Image"))
            .clicked()
        {
            add = Some((Widget::Image, "", Flow::Overlay, false));
            ui.close();
        }
        if layer == Layer::Settings && ui.button("Control hints toggle").clicked() {
            add = Some((
                Widget::Toggle {
                    setting: zeph_ui::ToggleSetting::ControlHints,
                },
                "CONTROL HINTS",
                Flow::Overlay,
                false,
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
                Flow::Overlay,
                false,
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
            add = Some((Widget::TextEntry, "TYPE A NAME", Flow::Overlay, false));
            ui.close();
        }
        if let Some((kind, text, flow, scroll_y)) = add
            && let Some(id) = next_widget_id(document)
        {
            let mut layout = zeph_ui::Layout {
                flow,
                scroll_y,
                gap: if flow == Flow::Overlay { 0.0 } else { 8.0 },
                ..Default::default()
            };
            if matches!(layer, Layer::Named(_)) && parent.is_none() && kind == Widget::Panel {
                layout.anchor = [zeph_ui::Anchor::Stretch; 2];
            }
            if matches!(kind, Widget::Section { .. }) {
                layout.anchor[0] = zeph_ui::Anchor::Stretch;
                layout.padding = [12.0, 8.0, 12.0, 8.0];
            } else if scroll_y && parent.is_some() {
                layout.anchor[0] = zeph_ui::Anchor::Stretch;
                layout.size = Some([360.0, 180.0]);
            } else if kind == Widget::Panel
                && parent.is_some_and(|id| {
                    document
                        .nodes
                        .iter()
                        .any(|node| node.id == id && matches!(node.kind, Widget::Section { .. }))
                })
            {
                layout.anchor[0] = zeph_ui::Anchor::Stretch;
                layout.min_size[1] = 120.0;
            }
            return Some(PanelAction::Edit(RuntimeUiEdit::AddWidget {
                node: Node {
                    id,
                    parent,
                    layer: parent.is_none().then_some(layer),
                    text: text.into(),
                    layout,
                    font: if scene.uses_shaped_ui_font()
                        && matches!(
                            kind,
                            Widget::Button { .. }
                                | Widget::Label
                                | Widget::Section { .. }
                                | Widget::ItemList { .. }
                        ) {
                        TextFace::Proportional
                    } else {
                        TextFace::Default
                    },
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
                    kind,
                    ..Default::default()
                },
            }));
        }
        None
    }
}
