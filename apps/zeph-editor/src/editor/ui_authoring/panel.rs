use std::sync::Arc;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Project, RuntimeUiMode, Scene, editing::RuntimeUiEdit};
use zeph_ui::{Document, Flow, Layer, Node, TextFace, Widget, WidgetId};

use crate::editor::workbench_inspector::{
    inspector_button_width, inspector_identity, inspector_toolbar,
};

use super::{
    Authoring, PanelAction, default_intent, effective_layer, hierarchy, inspector, next_widget_id,
    scene_startup_page, startup_preview,
};

#[cfg(test)]
mod tests;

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
        let uses = project
            .scenes
            .iter()
            .filter(|scene| scene.runtime_ui_id() == Some(document_id))
            .count();
        if self.draft.is_none() || !in_inspector {
            ui.horizontal_wrapped(|ui| {
                ui.weak(egui::RichText::new(document_id.as_str()).monospace());
                if uses > 1 {
                    ui.weak(format!("Shared by {uses} scenes"));
                }
            });
        }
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
        let widget = draft.original.id;
        if in_inspector {
            self.show_widget_properties = true;
            return self.widget_properties(
                ui,
                scene,
                document_id,
                document,
                assets,
                project,
                widget,
            );
        }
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
            self.widget_properties(ui, scene, document_id, document, assets, project, widget)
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

    fn document_options(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        document_id: &AssetId,
        document: &Document,
        project: &Project,
    ) -> Option<PanelAction> {
        super::starter::attachment_summary(ui, scene, document_id, project);
        if scene.runtime_ui_mode() == RuntimeUiMode::Inherit
            && !scene.has_runtime_ui_override()
            && ui.button("Attach local UI…").clicked()
        {
            return Some(PanelAction::AttachLocalUi);
        }
        let settings = self
            .settings
            .unwrap_or_else(|| startup_preview(scene_startup_page(scene, document)));
        if let Some(edit) = super::scaling::controls(ui, document_id, document, settings) {
            return Some(PanelAction::Edit(edit));
        }
        if let Some(action) = super::pages::scene_startup(ui, scene, document) {
            return Some(action);
        }
        if let Some(action) = self.page.controls(ui, document, settings.layer) {
            return Some(action);
        }
        let configured = inspector::preview_guides(
            ui,
            settings,
            self.settings.is_some(),
            &mut self.focus_guides,
        );
        if let Some(configured) = configured {
            return Some(PanelAction::Preview(Some(configured)));
        }
        if let Some(edit) = inspector::layer_focus(ui, document, settings.layer) {
            return Some(PanelAction::Edit(edit));
        }
        None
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

    #[expect(
        clippy::too_many_arguments,
        reason = "The property view takes the selected widget and its editor document and assets"
    )]
    fn widget_properties(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        document_id: &AssetId,
        document: &Document,
        assets: &super::super::assets::AssetBrowser,
        project: &Project,
        widget: WidgetId,
    ) -> Option<PanelAction> {
        let draft = self.draft.as_mut()?;
        let linked = project.linked_ui_component(document_id, widget);
        let source = project.ui_component_source(document_id, widget);
        let layer = effective_layer(document, &draft.original);
        let bindable = layer == Layer::Hud && draft.original.kind == Widget::Label;
        self.script_name.sync(scene, document_id, widget);
        let identity = format!("Widget #{widget}");
        let context = format!(
            "{} / {}",
            inspector::widget_kind(&draft.original),
            document_id.as_str()
        );
        inspector_identity(
            ui,
            inspector::widget_name(&draft.original),
            &identity,
            &context,
            None,
            false,
        );
        if let Some((name, _)) = linked {
            ui.weak(format!("Linked component / {name}"));
        } else if let Some(name) = source {
            ui.weak(format!("Component source / {name}"));
        }
        let actions_width = inspector_button_width(ui, "Actions");
        let mut action = inspector_toolbar(
            ui,
            ("widget-inspector-header", document_id.as_str()),
            &mut self.property_filter,
            true,
            actions_width,
            |ui| {
                ui.menu_button("Actions", |ui| {
                    if let Some(edit) = component_actions(ui, project, document_id, widget) {
                        ui.close();
                        Some(PanelAction::Edit(edit))
                    } else if linked.is_none_or(|(_, root)| root == widget)
                        && source.is_none()
                        && ui.button("Delete widget and children").clicked()
                    {
                        ui.close();
                        Some(PanelAction::Edit(RuntimeUiEdit::DeleteWidget { widget }))
                    } else {
                        None
                    }
                })
                .inner
                .flatten()
            },
        );
        let (apply, revert) = ui.horizontal_wrapped(|ui| {
            let apply_hint = "Changes apply when you leave a text field or finish editing. Enter applies single-line text.";
            let apply = ui
                .add_enabled(
                    draft.dirty() && draft.actions_complete(),
                    egui::Button::new("Apply widget"),
                )
                .on_hover_text(apply_hint)
                .on_disabled_hover_text(apply_hint)
                .clicked();
            let revert = ui
                .add_enabled(draft.dirty(), egui::Button::new("Revert"))
                .clicked();
            (apply, revert)
        }).inner;
        if let Some(error) = &draft.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(error) = self.script_name.error() {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        if revert {
            if let Some(id) = draft.active_input {
                ui.memory_mut(|memory| memory.surrender_focus(id));
                ui.data_mut(|data| data.remove::<String>(id));
            }
            draft.revert();
        }
        let before = draft.value.clone();
        let previous_input = draft.active_input;
        if let Some(id) = previous_input
            && (!self.show_widget_properties || ui.input(|input| !input.focused))
        {
            ui.memory_mut(|memory| memory.surrender_focus(id));
        }
        let mut inputs = inspector::WidgetInputs {
            active: None,
            dragging: false,
            focus_text: std::mem::take(&mut self.focus_text),
            named_action: &mut draft.named_action,
            action_list: &mut draft.action_list,
        };
        let filter = self.property_filter.to_lowercase();
        let binding_action = egui::ScrollArea::vertical()
            .id_salt(("runtime-ui-properties", document_id.as_str(), widget))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut binding_action = None;
                ui.push_id((document_id.as_str(), widget), |ui| {
                    if linked.is_some() {
                        inspector::linked_widget(
                            ui,
                            &mut draft.value,
                            &mut inputs,
                            filter.trim(),
                            |ui, sections| {
                                binding_action = self.script_name.show(ui, sections, scene, widget);
                            },
                        );
                        return;
                    }
                    inspector::widget(
                        ui,
                        document,
                        scene,
                        project,
                        layer,
                        &mut draft.value,
                        &mut inputs,
                        filter.trim(),
                        |ui, sections, node, inputs| {
                            if !matches!(node.kind, Widget::ProgressBar { .. }) {
                                sections.show(
                                    ui,
                                    "Appearance",
                                    true,
                                    &[
                                        "style",
                                        "background image",
                                        "texture",
                                        "fit",
                                        "nine-slice",
                                        "slice margins",
                                        "draw center",
                                        "transparency",
                                    ],
                                    |ui| {
                                        inspector::widget_style(ui, node);
                                        super::image::controls(
                                            ui,
                                            node,
                                            project,
                                            &mut self.image_picker,
                                            assets,
                                            inputs,
                                        );
                                    },
                                );
                            }
                            if matches!(node.kind, Widget::Button { .. }) {
                                binding_action = super::button_appearance::section(
                                    ui,
                                    sections,
                                    document,
                                    node,
                                    &mut self.button_sound_pickers,
                                    assets,
                                )
                                .map(PanelAction::Edit);
                            }
                            if node.supports_text_style() {
                                let searching = sections.searching();
                                binding_action = sections
                                    .show(
                                        ui,
                                        "Typography",
                                        true,
                                        &[
                                            "text style",
                                            "font",
                                            "font size",
                                            "spacing",
                                            "alignment",
                                            "kerning",
                                            "outline",
                                            "shadow",
                                        ],
                                        |ui| {
                                            super::style_picker::controls(
                                                ui,
                                                scene,
                                                document,
                                                node,
                                                &mut self.font_picker,
                                                assets.fonts(),
                                                inputs,
                                                searching,
                                            )
                                        },
                                    )
                                    .flatten()
                                    .map(PanelAction::Edit)
                                    .or(binding_action.take());
                            } else if node.kind == Widget::TextEntry {
                                sections.show(
                                    ui,
                                    "Typography",
                                    true,
                                    &["font", "font size"],
                                    |ui| {
                                        super::typography::entry_controls(
                                            ui,
                                            scene,
                                            node,
                                            &mut self.font_picker,
                                            assets.fonts(),
                                            inputs,
                                        );
                                    },
                                );
                            }
                            if scene.entities().is_some() {
                                binding_action = sections
                                    .show(
                                        ui,
                                        "Gameplay visibility",
                                        scene.gameplay_visibility(widget).is_some(),
                                        &["toggle", "show when", "hidden"],
                                        |ui| {
                                            super::gameplay_binding::visibility(
                                                ui, project, scene, widget,
                                            )
                                        },
                                    )
                                    .flatten()
                                    .or(binding_action.take());
                            }
                            if bindable {
                                binding_action = sections
                                    .show(
                                        ui,
                                        "Gameplay text",
                                        true,
                                        &["gameplay variable", "prefix", "binding"],
                                        |ui| {
                                            self.gameplay_binding.show(
                                                ui,
                                                project,
                                                scene,
                                                document_id,
                                                widget,
                                            )
                                        },
                                    )
                                    .flatten()
                                    .or(binding_action.take());
                            }
                            let script_action = self.script_name.show(ui, sections, scene, widget);
                            binding_action = binding_action.take().or(script_action);
                        },
                    );
                });
                binding_action
            })
            .inner;
        self.script_name.observe_blur(ui.ctx());
        if ui.is_enabled() && self.script_name.pending() {
            ui.ctx().request_repaint();
        }
        draft.active_input = inputs.active;
        let automatic = !inputs.dragging
            && (previous_input.is_some() && previous_input != draft.active_input
                || draft.active_input.is_none() && !draft.value.same_authored_values(&before));
        let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
        if action.is_none()
            && ui.is_enabled()
            && !revert
            && (apply || automatic && !cancelled)
            && draft.actions_complete()
            && draft.dirty()
        {
            if binding_action.is_some() {
                draft.active_input = previous_input;
                ui.ctx().request_repaint();
                return binding_action;
            }
            action = Some(PanelAction::Edit(RuntimeUiEdit::SetWidget {
                node: draft.value.clone(),
            }));
        }
        action.or(binding_action).or_else(|| {
            if !ui.is_enabled() {
                return None;
            }
            self.script_name
                .take_text(ui.ctx(), false)
                .ok()
                .flatten()
                .map(|text| PanelAction::SetScriptName { widget, text })
        })
    }
}

fn component_actions(
    ui: &mut egui::Ui,
    project: &Project,
    document: &AssetId,
    widget: WidgetId,
) -> Option<RuntimeUiEdit> {
    if let Some((_, root)) = project.linked_ui_component(document, widget) {
        if ui.button("Reset local overrides").clicked() {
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
